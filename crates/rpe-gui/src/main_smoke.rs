//! Headless smoke test of the app's state layer: no window, no GPU. Exercises
//! the same Session-driven transitions the UI triggers and asserts they
//! persist through the catalog, plus `egui_kittest` interaction tests that
//! drive real pointer input through the actual widgets.
use super::*;
use crate::library_filter::RatingOp;
use rpe_catalog::{Catalog, FolderFilter, GroupBy, Module, NewAsset};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

#[test]
fn mask_overlay_tints_effective_coverage_without_reapplying_opacity() {
    let image = mask_overlay_image(&RenderedMaskCoverage {
        width: 3,
        height: 1,
        coverage: vec![0.0, 0.5, 1.0],
    });
    assert_eq!(image.pixels[0].a(), 0);
    assert_eq!(image.pixels[1].a(), 63);
    assert_eq!(image.pixels[2].a(), 127);
}

#[test]
fn ensure_catalog_parent_creates_missing_directory() {
    let root = tempfile::tempdir().unwrap();
    let catalog = root.path().join("missing").join("catalog.rpedb");
    ensure_catalog_parent(&catalog).unwrap();
    assert!(catalog.parent().unwrap().is_dir());
}

// Actually exercises the OS Trash, so it only runs on macOS (where the
// NsFileManager backend matters for #166); hosted CI is Linux-only and its
// trash backend needs an XDG trash dir that may not exist in the sandbox.
#[cfg(target_os = "macos")]
#[test]
fn move_to_trash_removes_the_file_from_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rpe166_trash_me.bin");
    std::fs::write(&file, b"delete me").unwrap();
    assert!(file.exists());
    move_to_trash(&file).expect("NsFileManager trash succeeds");
    // The file was moved to the Trash (recoverable), so it's gone from here.
    assert!(!file.exists());
}

#[test]
fn before_compare_carries_crop_and_orientation_but_resets_edits() {
    // The working state: a crop + orientation plus some tonal/color edits.
    let working = DevelopSettings {
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.4,
            angle: 3.0,
        }),
        orientation: Some(Orientation::Rotate90),
        exposure: 1.5,
        contrast: 40.0,
        saturation: -20.0,
        ..DevelopSettings::default()
    };

    let before = before_compare_settings(&working);

    // Framing is shared, so before/after line up.
    assert_eq!(before.crop, working.crop);
    assert_eq!(before.orientation, working.orientation);
    // ...but the tonal/color look is reset to the as-shot baseline.
    let baseline = DevelopSettings::default();
    assert_eq!(before.exposure, baseline.exposure);
    assert_eq!(before.contrast, baseline.contrast);
    assert_eq!(before.saturation, baseline.saturation);
}

#[test]
fn mask_before_compare_omits_only_the_active_mask() {
    let first = Mask::from_geometry(MaskGeometry::Linear {
        start: [0.2, 0.5],
        end: [0.8, 0.5],
    });
    let second = Mask::from_geometry(MaskGeometry::Radial {
        center: [0.5, 0.5],
        radius: [0.3, 0.2],
        feather: 0.5,
        angle: 12.0,
    });
    let working = DevelopSettings {
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.7,
            height: 0.6,
            angle: 2.0,
        }),
        orientation: Some(Orientation::Rotate90),
        exposure: 1.25,
        contrast: 30.0,
        masks: vec![first.clone(), second],
        ..DevelopSettings::default()
    };

    let before = mask_before_compare_settings(&working, 1).unwrap();
    assert_eq!(before.crop, working.crop);
    assert_eq!(before.orientation, working.orientation);
    assert_eq!(before.exposure, working.exposure);
    assert_eq!(before.contrast, working.contrast);
    assert_eq!(before.masks, vec![first]);
    assert!(mask_before_compare_settings(&working, 2).is_none());
}

#[test]
fn mask_before_hold_switches_rendered_output_without_mutating_the_session() {
    use rpe_core::{CpuRenderer, DecodedRaw, ImageMetadata, RenderParams, Renderer};

    let (mut app, _) = app_in_develop();
    let mut active = Mask::from_geometry(MaskGeometry::Raster {
        width: 1,
        height: 1,
        data: vec![255],
        source: None,
    });
    active.adjustments.exposure = 2.0;
    app.develop.working_mut().exposure = 0.5;
    app.develop.working_mut().masks.push(active);
    app.enter_mask_mode();
    let settings_json = app.develop.working().to_json().unwrap();

    let raw = DecodedRaw {
        metadata: ImageMetadata {
            make: "synth".into(),
            model: "mask-before".into(),
            lens: None,
            iso: None,
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: 16,
            height: 16,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 16,
            white_level: 4095,
            black_levels: vec![0.0; 4],
            wb_coeffs: [1.0; 4],
            color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        },
        width: 16,
        height: 16,
        samples: vec![1000; 16 * 16],
        as_shot_estimate: Default::default(),
    };
    let render = |settings: &DevelopSettings| {
        CpuRenderer::default()
            .render(&raw, settings, &RenderParams::full())
            .unwrap()
            .image
            .rgba
    };
    let after = render(app.develop.working());

    // Drive the real configurable semantic binding: key down selects the
    // active-mask-omitted recipe, key up returns to the exact edited output.
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.handle_keys(ui.ctx()), app);
    harness.key_down(egui::Key::Backslash);
    harness.step();
    let before_settings = harness
        .state()
        .mask_before_settings()
        .expect("holding before in Mask mode resolves a comparison recipe");
    let before = render(&before_settings);
    assert_ne!(before, after, "omitting the active mask changes pixels");

    harness.key_up(egui::Key::Backslash);
    harness.step();
    assert!(
        harness.state().mask_before_settings().is_none(),
        "release restores the edited recipe"
    );
    assert_eq!(render(harness.state().develop.working()), after);
    assert_eq!(
        harness.state().develop.working().to_json().unwrap(),
        settings_json
    );
    let edit = harness.state().mask_edit().expect("still masking");
    assert_eq!(edit.active, Some(0));
    assert!(edit.show_overlay, "coverage-overlay preference survives");
}

// resolve_clip_visibility: only clip_sticky_high/low persist across
// frames; alt_high/alt_low/hold are transient and OR'd in fresh each call.

#[test]
fn resolve_clip_visibility_all_off_shows_nothing() {
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(false, false, false, false, false),
        (false, false)
    );
}

#[test]
fn resolve_clip_visibility_alt_drag_only() {
    // Whites alt-drag: high only.
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(true, false, false, false, false),
        (true, false)
    );
    // Blacks alt-drag: low only.
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(false, true, false, false, false),
        (false, true)
    );
    // Exposure alt-drag: both.
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(true, true, false, false, false),
        (true, true)
    );
}

#[test]
fn resolve_clip_visibility_hold_only_shows_both() {
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(false, false, true, false, false),
        (true, true)
    );
}

#[test]
fn resolve_clip_visibility_sticky_high_via_triangle_then_hold_also_pressed() {
    // Sticky high alone: only high shows.
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(false, false, false, true, false),
        (true, false)
    );
    // Hold pressed on top of that: both paths to show_high are true, low
    // now shows too (from hold), high still shows (sticky OR hold).
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(false, false, true, true, false),
        (true, true)
    );
}

#[test]
fn resolve_clip_visibility_ignores_transient_state_for_stickiness() {
    // Sticky bits alone (no transient triggers) still show - this is what
    // makes the toggle hotkey and triangle clicks "sticky" across frames.
    assert_eq!(
        crate::clip_overlay::resolve_clip_visibility(false, false, false, true, true),
        (true, true)
    );
}

#[test]
fn toggle_clip_sticky_after_only_one_triangle_was_on_turns_both_off() {
    // Walk through the exact scenario from the design doc: a triangle
    // click set sticky_high=true, sticky_low=false (independent single-end
    // flip). The toggle hotkey then computes `!(high || low)` = false and
    // sets BOTH to false - it does not simply flip each bit independently.
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    app.preview_state.clip_mut().toggle_sticky_high();
    let clip = app.preview_state.clip();
    assert!(clip.sticky_high() && !clip.sticky_low(), "triangle set-up");
    app.toggle_clip_sticky();
    let clip = app.preview_state.clip();
    assert!(!clip.sticky_high(), "toggle must turn sticky_high off");
    assert!(!clip.sticky_low(), "toggle must leave sticky_low off");

    // Pressing again with both off turns both on.
    app.toggle_clip_sticky();
    let clip = app.preview_state.clip();
    assert!(clip.sticky_high());
    assert!(clip.sticky_low());
}

#[test]
fn sticky_clip_overlay_still_resolves_in_develop_fullscreen() {
    // Regression: `clip_overlay_visible` used to only be recomputed inside
    // `develop_controls` (the Basic tone panel), which is skipped entirely
    // in Develop fullscreen mode (no sidebar). A sticky overlay toggled on
    // before or during fullscreen would then stay frozen at whatever
    // `clip_overlay_visible` last was, since nothing re-ran
    // `resolve_clip_visibility`. `develop_view` now resolves it
    // unconditionally every frame regardless of fullscreen.
    let (mut app, ids) = app_with_photos(1);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.preview_state.filmstrip_mut().set_fullscreen(true);
    // Sticky-on before `develop_view` ever ran with this state — if
    // visibility were only resolved inside the (skipped) Basic panel,
    // `clip_overlay_visible` would still read its stale default (false).
    app.preview_state.clip_mut().toggle_sticky_both();

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.develop_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();

    assert!(
        harness.state().preview_state.filmstrip().fullscreen(),
        "fullscreen must still be active for this to be a meaningful check"
    );
    assert_eq!(
        harness.state().preview_state.clip().visible(),
        (true, true),
        "sticky overlay must resolve to visible even while the Basic panel is hidden"
    );
}

/// A histogram with some pixels clipping in every channel at both ends, so
/// the corner triangles paint a visible (non-dim) color regardless of
/// which end the geometry test targets.
fn clipped_histogram() -> RgbHistogram {
    let bins = 32;
    let mut r = vec![0u32; bins];
    let mut g = vec![0u32; bins];
    let mut b = vec![0u32; bins];
    r[0] = 3;
    r[bins - 1] = 3;
    g[0] = 3;
    g[bins - 1] = 3;
    b[0] = 3;
    b[bins - 1] = 3;
    RgbHistogram {
        r,
        g,
        b,
        luma: vec![1; bins],
    }
}

/// Clicking the histogram's bottom-left triangle reports `ClipEnd::Low`
/// and the top-right triangle reports `ClipEnd::High` — the geometry
/// `draw_histogram` uses to map a click position to an end. Driven through
/// a real `egui_kittest` harness with synthetic pointer events (the
/// triangles are painter shapes, not labeled widgets, so there's no
/// accessible-role query to click through instead).
#[test]
fn histogram_triangle_click_geometry_maps_to_the_correct_end() {
    use egui::{Event, Modifiers, PointerButton};

    let hist = clipped_histogram();
    let summary = ClipSummary {
        high_channels: 0b111,
        low_channels: 0b111,
    };

    // (clicked end, histogram rect) — the rect is captured from the real
    // layout pass rather than assumed at (0,0), since the harness's
    // default panel margins would otherwise throw off the click position.
    let click_and_get_end = |pos_frac: (f32, f32)| -> Option<ClipEnd> {
        let hist = hist.clone();
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, state: &mut (Option<ClipEnd>, egui::Rect)| {
                let top_left = ui.cursor().min;
                let width = ui.available_width();
                state.0 = draw_histogram(ui, &hist, HistogramView::Rgb, summary);
                state.1 = egui::Rect::from_min_size(top_left, egui::vec2(width, 96.0));
            },
            (None::<ClipEnd>, egui::Rect::NOTHING),
        );
        // +16 accounts for egui_kittest's default 8px outer margin on top
        // and bottom, so the full 96px-tall histogram rect stays inside
        // the harness's clip rect (otherwise the bottom triangle's pointer
        // events land outside the clipped-out region and never hit it).
        harness.set_size(egui::vec2(300.0, 96.0 + 16.0));
        harness.run();
        let rect = harness.state().1;
        let pos = egui::pos2(
            rect.left() + rect.width() * pos_frac.0,
            rect.top() + rect.height() * pos_frac.1,
        );
        let press = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        harness.event(Event::PointerMoved(pos));
        harness.step();
        harness.event(press(true));
        harness.step();
        harness.event(press(false));
        harness.step();
        harness.state().0
    };

    // Bottom-left corner (shadow/low triangle): a point well inside its
    // small hit rect, near the bottom-left of the histogram strip.
    assert_eq!(click_and_get_end((0.01, 0.98)), Some(ClipEnd::Low));
    // Top-right corner (highlight/high triangle).
    assert_eq!(click_and_get_end((0.99, 0.02)), Some(ClipEnd::High));
    // Dead center: neither triangle, no toggle.
    assert_eq!(click_and_get_end((0.5, 0.5)), None);
}

#[test]
fn recovery_screen_lists_known_backups_and_keeps_the_open_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("t.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let info = cat.backup(BackupReason::Manual).unwrap();
    drop(cat);

    let screen = RecoveryScreen::new(db, "file is not a database".to_string());
    assert_eq!(screen.error, "file is not a database");
    // Opening a fresh catalog also takes a scheduled backup (none existed
    // yet), so the manual one from above isn't the only one on disk.
    assert!(screen.backups.iter().any(|b| b.path == info.path));
}

#[test]
fn new_with_report_surfaces_a_migration_banner() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("t.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let backup_info = cat.backup(BackupReason::Manual).unwrap();
    drop(cat);
    let restored = Catalog::open_in_memory().unwrap();

    let report = OpenReport {
        migrated_from: Some(0),
        premigration_backup: Some(backup_info.clone()),
        scheduled_backup: None,
    };
    let app = RpeApp::new_with_report(restored, report);
    assert!(app.status.contains("upgraded from v0"), "{}", app.status);
    assert!(
        app.status.contains(&backup_info.path.display().to_string()),
        "{}",
        app.status
    );
}

#[test]
fn debug_overlay_rows_report_sections_and_version() {
    let (app, _ids) = app_with_photos(1);
    let ctx = egui::Context::default();
    let rows = app.debug_overlay_rows(&ctx);

    let headers: Vec<&str> = rows
        .iter()
        .filter(|(_, value)| value.is_empty())
        .map(|(label, _)| label.as_str())
        .collect();
    assert_eq!(headers, ["Timing", "Build", "Memory"]);

    let version = rows
        .iter()
        .find(|(label, _)| label == "version")
        .map(|(_, value)| value.as_str());
    assert_eq!(version, Some(env!("CARGO_PKG_VERSION")));
}

#[test]
fn debug_overlay_rows_git_sha_is_real() {
    let (app, _ids) = app_with_photos(1);
    let ctx = egui::Context::default();
    let rows = app.debug_overlay_rows(&ctx);

    let git_sha = rows
        .iter()
        .find(|(label, _)| label == "git")
        .map(|(_, value)| value.as_str())
        .expect("git row present");

    assert_ne!(
        git_sha, "unknown",
        "test runs always execute from a git checkout"
    );
    let is_short_hex_sha = (7..=40).contains(&git_sha.len())
        && git_sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    assert!(is_short_hex_sha, "git row {git_sha:?} is not a hex SHA");
}

#[test]
fn debug_overlay_only_paints_while_enabled() {
    use egui_kittest::kittest::Queryable;

    let harness_for = |debug_overlay: bool| {
        let (mut app, _ids) = app_with_photos(1);
        app.debug_overlay = debug_overlay;
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.debug_overlay_ui(&ctx);
            },
            app,
        );
        // The overlay requests continuous repaint while visible (so
        // FPS/memory stay live), which trips `run`'s runaway-repaint
        // guard; a single `step` is enough to render one frame.
        harness.step();
        harness
    };

    let disabled = harness_for(false);
    assert!(
        disabled.query_by_label(env!("CARGO_PKG_VERSION")).is_none(),
        "overlay must not render while disabled"
    );

    let enabled = harness_for(true);
    assert!(
        enabled.query_by_label(env!("CARGO_PKG_VERSION")).is_some(),
        "overlay must render once enabled"
    );
}

#[test]
fn middle_drag_pans_the_zoomed_preview_while_masking() {
    // End-to-end through the real preview gesture path: while masking owns
    // the primary pointer, a middle-button drag still pans the zoomed image
    // and paints no stroke.
    let (mut app, ids) = app_with_photos(1);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            let tex = ctx.load_texture(
                "test-preview",
                egui::ColorImage::filled([64, 64], egui::Color32::GRAY),
                egui::TextureOptions::default(),
            );
            let compare = app.preview_state.before_after();
            app.preview_image(
                ui,
                &ctx,
                // A large logical image so the zoomed view is bigger than the
                // viewport on both axes and the pan can't be clamped away.
                PreviewFrame {
                    full: egui::vec2(4000.0, 3000.0),
                    after_tex: &tex,
                    before_tex: None,
                    compare,
                    clip_source: None,
                    clip_generation: 0,
                },
            );
        },
        app,
    );
    harness.set_size(egui::vec2(600.0, 500.0));
    harness.run();

    // Zoom in so panning has an effect (pan is a no-op while fit).
    harness
        .state_mut()
        .preview_state
        .zoom_mut()
        .zoom_by(3.0, None);
    harness.run();
    assert!(!harness.state().preview_state.zoom().is_fit(), "zoomed in");
    let before = harness.state().preview_state.zoom().center();

    // Establish the pointer over the preview and let it settle so the drag
    // frame has a well-defined previous position (so `pointer.delta()` is the
    // p0->p1 move, not a spurious first-frame jump).
    let p0 = egui::pos2(300.0, 250.0);
    let p1 = egui::pos2(360.0, 300.0);
    harness.event(egui::Event::PointerMoved(p0));
    harness.run();

    // Press the middle button and drag to p1 in one frame batch.
    {
        let events = &mut harness.input_mut().events;
        events.push(egui::Event::PointerButton {
            pos: p0,
            button: egui::PointerButton::Middle,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        events.push(egui::Event::PointerMoved(p1));
    }
    harness.run();

    let after = harness.state().preview_state.zoom().center();
    assert_ne!(after, before, "middle-drag panned the view");
    // Dragging right/down pins the image's center further left/up (the image
    // follows the cursor), so `center` decreases on both axes.
    assert!(after.x < before.x && after.y < before.y, "pan direction");

    // Masking stayed active and the middle-drag painted no stroke.
    assert!(harness.state().mask_edit().is_some(), "still masking");
    assert!(
        harness.state().develop.working().masks.is_empty(),
        "middle-drag painted no stroke"
    );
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

/// Drive a horizontal pointer drag across the real [`slider`] widget and
/// return the resulting value. Each queued event is its own frame, so the
/// per-frame `pointer.delta()` the fine-adjust path reads is realistic.
/// `dx == 0.0` performs a press with no movement (no drag).
fn drag_slider(
    harness: &mut egui_kittest::Harness<f32>,
    rail: egui::Rect,
    start: f32,
    dx: f32,
    shift: bool,
) -> f32 {
    use egui::{Event, Modifiers, PointerButton};
    *harness.state_mut() = start;
    harness.input_mut().modifiers = Modifiers {
        shift,
        ..Default::default()
    };
    let y = rail.center().y;
    let x0 = rail.left() + rail.width() * 0.35;
    let press = |pressed, x: f32| Event::PointerButton {
        pos: egui::pos2(x, y),
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers {
            shift,
            ..Default::default()
        },
    };
    harness.event(press(true, x0));
    let steps = 8;
    for i in 1..=steps {
        harness.event(Event::PointerMoved(egui::pos2(
            x0 + dx * (i as f32 / steps as f32),
            y,
        )));
    }
    harness.event(press(false, x0 + dx));
    harness.step();
    harness.input_mut().modifiers = Modifiers::default();
    *harness.state()
}

/// A headless harness rendering a single [`slider`] over `range` with a fixed
/// 200px rail, so drag geometry is predictable. `fine` follows the Shift
/// modifier just like the real develop pane.
fn slider_harness(range: std::ops::RangeInclusive<f32>) -> egui_kittest::Harness<'static, f32> {
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, value: &mut f32| {
            ui.spacing_mut().slider_width = 200.0;
            let keymap = Keymap::default();
            let fine = ui.input(|i| keymap.gesture_active(MouseGesture::FineAdjust, i.modifiers));
            slider(ui, "Test", value, range.clone(), 0.0, fine);
        },
        0.0f32,
    );
    harness.set_size(egui::vec2(360.0, 60.0));
    harness.run();
    harness
}

/// The draggable rail's screen rect. A Slider exposes two nodes labelled
/// "Test" (the rail and the value spinbox); the rail has role `Slider`.
fn slider_rail(harness: &egui_kittest::Harness<f32>) -> egui::Rect {
    use egui_kittest::kittest::Queryable;
    harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Test")
        .rect()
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

fn fake_asset() -> NewAsset {
    let md = ImageMetadata {
        make: "Sony".into(),
        model: "ILCE-1M2".into(),
        lens: None,
        iso: Some(125),
        shutter_speed: Some(1.0 / 250.0),
        aperture: Some(4.0),
        focal_length: Some(600.0),
        captured_at: Some("2026-06-13T08:05:25".into()),
        orientation: Orientation::Normal,
        width: 8672,
        height: 5784,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 16,
        white_level: 15360,
        black_levels: vec![512.0; 4],
        wb_coeffs: [2.0, 1.0, 1.7, 1.0],
        color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        active_area: None,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    };
    NewAsset {
        path: "/photos/a.arw".into(),
        filename: "a.arw".into(),
        content_hash: "hash-a".into(),
        file_size: 54_000_000,
        captured_at: md.captured_at.clone(),
        metadata: md,
        develop: DevelopSettings::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    }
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
    // sorted), and pump_import merges each with AssetSnapshot::insert_sorted.
    let mut merged = AssetSnapshot::default();
    for id in &ids {
        merged.insert_sorted(cat.get(*id).unwrap().unwrap());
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

fn detail_harness(
    mut app: RpeApp,
    id: rpe_catalog::AssetId,
) -> egui_kittest::Harness<'static, RpeApp> {
    app.develop.history.settled = app.develop.working().clone();
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            ui.spacing_mut().slider_width = 260.0;
            app.develop_controls(ui, id);
            let ctx = ui.ctx().clone();
            app.record_history(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(520.0, 1600.0));
    harness.run();
    harness
}

fn primary_clicks(
    harness: &mut egui_kittest::Harness<'static, RpeApp>,
    pos: egui::Pos2,
    count: usize,
) {
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(pos));
    for _ in 0..count {
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
    }
    harness.run();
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
    assert!(harness
        .query_by_label("No Snapshots are available for this Develop version.")
        .is_some());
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

/// A version action (create/select/delete) must refresh the in-memory
/// asset cache (`self.assets`) for its own asset immediately, not leave it
/// to whatever unrelated action next calls `reload_assets` - otherwise
/// `export_settings_for` for that photo (once it's no longer the active
/// one) and the Library/filmstrip's `×N` version-count indicator would
/// read stale pre-mutation data (#276).
#[test]
fn version_actions_refresh_the_asset_cache_for_their_own_photo() {
    let (mut app, id) = app_in_develop();
    assert_eq!(app.asset(id).unwrap().versions.version_count, 1);

    app.create_version();
    app.develop.working_mut().exposure = 0.9;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    assert_eq!(
        app.asset(id).unwrap().versions.version_count,
        2,
        "the asset cache reflects the new version count immediately after create, \
         with no separate reload_assets() call needed"
    );
    assert_eq!(
        app.asset(id).unwrap().develop.exposure,
        0.9,
        "the asset cache's develop settings reflect the new active version's edits"
    );

    // Now switch the session to a different photo entirely (as a batch
    // export that doesn't include `id` would see it) and confirm the
    // stale-until-active-photo-changes risk doesn't apply either: `id`'s
    // cached row must already be fresh, independent of which photo is
    // active when a later read (e.g. an export) happens.
    let other_id = app.session.catalog.insert_asset(&fake_asset_n(99)).unwrap();
    app.reload_assets();
    app.session.set_active(other_id);
    app.sync_working();

    assert_eq!(
        app.export_settings_for(id).unwrap().exposure,
        0.9,
        "a batch export reading this photo after the session moved on still sees the version's own edits"
    );
    assert_eq!(app.asset(id).unwrap().versions.version_count, 2);
}

/// A rename collision must be visible in the UI via the returned
/// (deterministically suffixed) name, surfaced through the status line
/// when it differs from what the user typed (#276).
#[test]
fn rename_version_surfaces_collision_suffix_in_status() {
    let (mut app, _id) = app_in_develop();
    app.create_version(); // "Version 2" (or similar) alongside Primary
    let alt_id = app.develop.working_version.unwrap();

    app.develop.version_rename.begin(alt_id, "Primary");
    app.rename_version(alt_id);

    let renamed = app
        .develop
        .develop_versions
        .iter()
        .find(|v| v.id == alt_id)
        .unwrap();
    assert_ne!(
        renamed.name, "Primary",
        "a colliding name gets a deterministic suffix rather than clashing"
    );
    assert!(
        app.status.contains(&renamed.name) && app.status.contains("Primary"),
        "status surfaces the actual (suffixed) name when it differs from the request: {}",
        app.status
    );
}

/// A rename that doesn't collide is applied as-is with a plain
/// confirmation, and Primary can be renamed too (only its role is fixed).
#[test]
fn rename_version_applies_cleanly_when_no_collision() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    app.develop
        .version_rename
        .begin(primary_id, "My Primary Edit");
    app.rename_version(primary_id);

    assert_eq!(app.develop.develop_versions[0].name, "My Primary Edit");
    assert!(
        app.develop.develop_versions[0].is_primary,
        "role is unaffected by rename"
    );
    assert_eq!(app.status, "Develop version renamed.");
}

/// A case-only (or whitespace-only) rename request that resolves to the
/// version's own current name must NOT be reported as a collision with
/// "was already in use" - the catalog's no-op path returns the version's
/// existing name unchanged, which is not a naming collision with anyone,
/// let alone a different version (#276). Mirrors the equivalent snapshot
/// rename no-op test.
#[test]
fn rename_version_to_its_own_key_reports_no_change_not_a_collision() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    // "Primary" already is this version's name - a case-only request
    // must be a no-op, not a report of colliding with itself.
    app.develop.version_rename.begin(primary_id, " primary ");
    app.rename_version(primary_id);

    assert_eq!(
        app.develop.develop_versions[0].name, "Primary",
        "case/whitespace-only rename is a no-op"
    );
    assert_eq!(app.status, "Develop version name unchanged.");
}

/// Deleting the active alternative version returns the selection to
/// Primary (the catalog's own contract) and the app must re-sync to it;
/// deleting a non-active alternative leaves the current selection
/// untouched but still refreshes the version list/count (#276).
#[test]
fn delete_version_resyncs_when_active_else_only_refreshes_list() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    app.create_version();
    let alt_id = app.develop.working_version.unwrap();
    app.develop.working_mut().exposure = 0.5;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    assert_eq!(app.develop.develop_versions.len(), 2);

    // Delete the active (alt) version: must re-sync back to Primary.
    app.delete_version(alt_id);
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "deleting the active version returns to Primary"
    );
    assert_eq!(app.develop.develop_versions.len(), 1);
    assert!(app.develop.develop_versions[0].is_primary);

    // Create a fresh alternative, then delete it while a *different*
    // version (Primary) is active - selection must stay put.
    app.create_version();
    let alt2_id = app.develop.working_version.unwrap();
    app.select_version(primary_id);
    assert_eq!(app.develop.working_version, Some(primary_id));
    app.delete_version(alt2_id);
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "deleting a non-active version doesn't disturb the current selection"
    );
    assert_eq!(
        app.develop.develop_versions.len(),
        1,
        "the version list refreshes even without a re-sync"
    );
}

/// Primary can never be deleted: the app rejects the action locally
/// before it would reach the catalog, with a clear status message rather
/// than a raw propagated error (#276).
#[test]
fn delete_version_rejects_primary_without_a_raw_error() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    app.delete_version(primary_id);

    assert_eq!(
        app.develop.develop_versions.len(),
        1,
        "Primary is still present"
    );
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "the active version is unchanged"
    );
    assert_eq!(app.status, "The Primary Develop version can't be deleted.");
}

/// A photo switch restores each photo's own previously-selected Develop
/// version - not always Primary (#276) - and the same holds after a
/// simulated file-backed catalog reopen, since selection is a plain
/// persisted read (`active_develop_version`), not session-local state.
#[test]
fn photo_switch_and_file_backed_reopen_restore_selected_version_per_photo() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("versions.sqlite");
    let (first_id, second_id, first_alt_id);
    {
        let catalog = Catalog::open(&db).unwrap();
        first_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
        second_id = catalog.insert_asset(&fake_asset_n(1)).unwrap();
        let mut app = RpeApp::new(catalog);

        // Photo 0: create and select an alternative.
        app.session.set_active(first_id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.create_version();
        first_alt_id = app.develop.working_version.unwrap();

        // Photo 1: stays on Primary.
        app.session.set_active(second_id);
        app.sync_working();
        let second_primary_id = app.develop.working_version.unwrap();

        // Switching back to photo 0 restores its alternative, not Primary.
        app.session.set_active(first_id);
        app.sync_working();
        assert_eq!(
            app.develop.working_version,
            Some(first_alt_id),
            "photo switch restores this photo's own selected version"
        );

        app.session.set_active(second_id);
        app.sync_working();
        assert_eq!(app.develop.working_version, Some(second_primary_id));
    }

    // Reopen the same catalog file entirely fresh and confirm the
    // per-photo selection survived (a plain persisted read, per
    // `active_develop_version`'s contract).
    {
        let catalog = Catalog::open(&db).unwrap();
        let mut app = RpeApp::new(catalog);
        app.session.set_active(first_id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        assert_eq!(
            app.develop.working_version,
            Some(first_alt_id),
            "the selected alternative survives a file-backed reopen"
        );
        assert!(!app
            .develop
            .develop_versions
            .iter()
            .any(|v| v.id == first_alt_id && v.is_primary));
    }
}

#[test]
fn detail_nr_controls_have_tooltips_and_double_click_defaults() {
    use egui_kittest::kittest::Queryable;
    let (mut app, id) = app_in_develop();
    app.develop.working_mut().color_nr = 80.0;
    app.develop.working_mut().luma_nr = 70.0;
    app.stage_working(DevelopAction::Auto);
    let mut harness = detail_harness(app, id);

    let color = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Color")
        .rect();
    let luma = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Luminance")
        .rect();

    harness.event(egui::Event::PointerMoved(color.center()));
    for _ in 0..4 {
        harness.step();
    }
    assert!(harness
        .query_by_label(
            "Color — reduces colored speckle; 25 matches the automatic default. Best judged at 100% zoom."
        )
        .is_some());

    harness.event(egui::Event::PointerMoved(luma.center()));
    for _ in 0..4 {
        harness.step();
    }
    assert!(harness
        .query_by_label(
            "Luminance — smooths brightness grain; 0 preserves original detail. Best judged at 100% zoom."
        )
        .is_some());

    primary_clicks(&mut harness, color.center(), 2);
    assert_eq!(harness.state().develop.working().color_nr, 25.0);
    primary_clicks(&mut harness, luma.center(), 2);
    assert_eq!(harness.state().develop.working().luma_nr, 0.0);
}

#[test]
fn settled_color_nr_drag_is_exactly_one_undo_step() {
    use egui_kittest::kittest::Queryable;
    let (app, id) = app_in_develop();
    let mut harness = detail_harness(app, id);
    let initial_rows = harness.state().develop.develop_history.len();
    let rail = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Color")
        .rect();
    let start = egui::pos2(rail.left() + rail.width() * 0.25, rail.center().y);
    let end = egui::pos2(rail.left() + rail.width() * 0.8, rail.center().y);
    harness.event(egui::Event::PointerMoved(start));
    harness.step();
    harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();
    assert_eq!(harness.state().develop.develop_history.len(), initial_rows);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        harness.event(egui::Event::PointerMoved(start.lerp(end, t)));
        harness.step();
        assert_eq!(harness.state().develop.develop_history.len(), initial_rows);
    }
    harness.event(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();

    assert_ne!(harness.state().develop.working().color_nr, 25.0);
    assert_eq!(harness.state().develop.history.undo.len(), 1);
    assert_eq!(
        harness.state().develop.develop_history.len(),
        initial_rows + 1
    );
    assert_eq!(
        harness.state().develop.develop_history[0].action_key,
        "color_noise_reduction"
    );
    harness.state_mut().undo();
    assert_eq!(harness.state().develop.working().color_nr, 25.0);
}

#[test]
fn settled_grade_hue_drag_is_exactly_one_undo_step() {
    use egui_kittest::kittest::Queryable;
    let (app, id) = app_in_develop();
    let mut harness = detail_harness(app, id);
    let initial_rows = harness.state().develop.develop_history.len();
    let rail = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Grade Hue")
        .rect();
    let start = egui::pos2(rail.left() + rail.width() * 0.1, rail.center().y);
    let end = egui::pos2(rail.left() + rail.width() * 0.65, rail.center().y);
    harness.event(egui::Event::PointerMoved(start));
    harness.step();
    harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        harness.event(egui::Event::PointerMoved(start.lerp(end, t)));
        harness.step();
        assert_eq!(harness.state().develop.develop_history.len(), initial_rows);
    }
    harness.event(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();

    assert!(harness.state().develop.working().color_grade.shadows.hue > 0.0);
    assert_eq!(harness.state().develop.history.undo.len(), 1);
    assert_eq!(
        harness.state().develop.develop_history.len(),
        initial_rows + 1
    );
    assert_eq!(
        harness.state().develop.develop_history[0].action_key,
        "grade_shadows_hue"
    );
    harness.state_mut().undo();
    assert_eq!(
        harness.state().develop.working().color_grade.shadows.hue,
        0.0
    );
}

fn app_in_develop() -> (RpeApp, rpe_catalog::AssetId) {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat.insert_asset(&fake_asset()).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    (app, id)
}

#[test]
fn develop_tool_transition_keeps_exactly_one_canvas_session() {
    let (mut app, _) = app_in_develop();
    for target in [
        DevelopToolMode::Edit,
        DevelopToolMode::Crop,
        DevelopToolMode::Mask,
        DevelopToolMode::Edit,
    ] {
        app.set_develop_tool_mode(target);
        // The payload now lives inside the variant, so "exactly one session"
        // is a type-level fact rather than something to assert. What is still
        // worth checking is that the transition lands on the mode asked for.
        assert_eq!(app.tool_mode(), target);
        assert_eq!(app.crop_edit().is_some(), target == DevelopToolMode::Crop);
        assert_eq!(app.mask_edit().is_some(), target == DevelopToolMode::Mask);
    }
}

#[test]
fn crop_to_mask_confirms_crop_and_mask_to_edit_clears_session() {
    let (mut app, _) = app_in_develop();
    app.set_develop_tool_mode(DevelopToolMode::Crop);
    app.crop_edit_mut().unwrap().crop.width = 0.5;
    app.set_develop_tool_mode(DevelopToolMode::Mask);
    assert_eq!(app.develop.working().crop.unwrap().width, 0.5);
    assert!(app.mask_edit().is_some());
    app.set_develop_tool_mode(DevelopToolMode::Edit);
    assert!(app.mask_edit().is_none());
}

#[test]
fn crop_mode_edits_are_undoable_live() {
    let (mut app, _id) = app_in_develop();
    app.enter_crop_mode();

    // A settled crop gesture writes through and lands one undo step.
    app.crop_edit_mut().unwrap().crop = Crop {
        x: 0.1,
        y: 0.1,
        width: 0.5,
        height: 0.5,
        angle: 0.0,
    };
    app.write_through_crop();
    app.commit_edit();
    assert_eq!(app.develop.working().crop.unwrap().width, 0.5);

    // A straighten gesture on top: a second step.
    let c = app.crop_edit().unwrap().crop;
    app.crop_edit_mut().unwrap().crop = crop::fit_angle(c, 5.0, 1.5);
    app.write_through_crop();
    app.commit_edit();
    assert_eq!(app.develop.working().crop.unwrap().angle, 5.0);

    // Undo inside crop mode peels the straighten off, and the overlay
    // rect follows the undone state.
    app.undo();
    assert_eq!(app.develop.working().crop.unwrap().angle, 0.0);
    assert_eq!(app.crop_edit().unwrap().crop.angle, 0.0);
    // …and again back to no crop at all (full-frame overlay).
    app.undo();
    assert_eq!(app.develop.working().crop, None);
    assert!(app.crop_edit().unwrap().crop.is_full_frame());

    // Redo replays and the overlay follows forward too.
    app.redo();
    assert_eq!(app.crop_edit().unwrap().crop.width, 0.5);

    // Esc reverts to the crop from entry (none), as a real edit.
    app.cancel_crop();
    assert_eq!(app.develop.working().crop, None);
}

#[test]
fn rotate_composes_and_normalizes_to_none_after_a_full_turn() {
    let (mut app, _id) = app_in_develop();

    app.apply_orientation_delta(Orientation::Rotate90);
    app.apply_orientation_delta(Orientation::Rotate90);
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate180)
    );

    app.apply_orientation_delta(Orientation::Rotate90);
    app.apply_orientation_delta(Orientation::Rotate90);
    assert_eq!(app.develop.working().orientation, None);
}

#[test]
fn rotate_is_one_undo_step_atomic_with_crop() {
    let (mut app, _id) = app_in_develop();
    app.develop.working_mut().crop = Some(Crop {
        x: 0.0,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    });
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    let steps_before = app.develop.history.undo.len();

    app.apply_orientation_delta(Orientation::Rotate90);
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        steps_before + 1,
        "one press = one undo step"
    );
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(
        app.develop.working().crop,
        Some(Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.5,
            angle: 0.0,
        })
    );

    app.undo();
    assert_eq!(app.develop.working().orientation, None);
    assert_eq!(app.develop.working().crop.unwrap().width, 0.5);

    app.redo();
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(app.develop.working().crop.unwrap().width, 1.0);
}

#[test]
fn rotate_remaps_the_crop_left_half_to_top_half() {
    let (mut app, _id) = app_in_develop();
    app.develop.working_mut().crop = Some(Crop {
        x: 0.0,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    });
    app.stage_working(DevelopAction::Auto);

    app.apply_orientation_delta(Orientation::Rotate90);

    assert_eq!(
        app.develop.working().crop,
        Some(Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.5,
            angle: 0.0,
        })
    );
}

#[test]
fn rotate_during_crop_mode_remaps_live_without_write_through_clobber() {
    let (mut app, _id) = app_in_develop();
    // A crop already exists when crop mode is entered, so `entered` (the
    // Esc target) captures a real pre-rotate rect rather than `None`.
    // Asymmetric (x != y, w != h) and binary-exact so the remap is exact
    // in f32, not just approximate.
    let pre_mode_crop = Crop {
        x: 0.125,
        y: 0.25,
        width: 0.25,
        height: 0.5,
        angle: 0.0,
    };
    app.develop.working_mut().crop = Some(pre_mode_crop);
    app.stage_working(DevelopAction::Auto);
    app.enter_crop_mode();
    assert_eq!(app.crop_edit().unwrap().entered, Some(pre_mode_crop));

    app.crop_edit_mut().unwrap().crop = Crop {
        x: 0.0,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    };
    app.crop_edit_mut().unwrap().ratio = crop::AspectRatio::Ratio(4, 3);
    app.crop_edit_mut().unwrap().locked = true;
    app.write_through_crop();
    app.commit_edit();

    app.apply_orientation_delta(Orientation::Rotate90);

    let edit = app.crop_edit().unwrap();
    assert_eq!(
        edit.crop,
        Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.5,
            angle: 0.0,
        }
    );
    assert_eq!(edit.ratio, crop::AspectRatio::Ratio(3, 4));
    assert!(edit.active.is_none());

    // The end-of-frame write-through must be a no-op: working.crop and
    // edit.crop were remapped identically, so nothing clobbers.
    let before = app.develop.working().crop;
    app.write_through_crop();
    assert_eq!(app.develop.working().crop, before);
    assert_eq!(
        app.develop.working().crop,
        settings_crop(app.crop_edit().unwrap().crop)
    );

    // Cancel restores the remapped entry rect, not the stale pre-rotate one.
    app.cancel_crop();
    assert_eq!(
        app.develop.working().crop,
        Some(Crop {
            x: 0.25,
            y: 0.125,
            width: 0.5,
            height: 0.25,
            angle: 0.0,
        })
    );
}

#[test]
fn mirror_flips_the_straighten_angle_sign() {
    let (mut app, _id) = app_in_develop();
    app.develop.working_mut().crop = Some(Crop {
        x: 0.1,
        y: 0.1,
        width: 0.5,
        height: 0.5,
        angle: 5.0,
    });
    app.stage_working(DevelopAction::Auto);

    app.apply_orientation_delta(Orientation::MirrorHorizontal);

    assert_eq!(app.develop.working().crop.unwrap().angle, -5.0);
}

#[test]
fn before_after_state_models_hold_toggle_and_shells_separately() {
    let mut state = BeforeAfter::default();
    assert_eq!(state.display(), DisplayImage::After);
    assert!(!state.needs_before());

    state.holding_before = true;
    assert_eq!(state.display(), DisplayImage::Before);
    assert!(state.needs_before());

    state.holding_before = false;
    state.toggled_before = true;
    assert_eq!(state.display(), DisplayImage::Before);

    state.set_shell(ComparisonShell::Wipe);
    assert_eq!(state.display(), DisplayImage::After);
    assert!(state.needs_before());

    state.set_shell(ComparisonShell::Split);
    assert!(state.needs_before());
}

#[test]
fn undo_redo_roundtrips_adjustments() {
    let (mut app, id) = app_in_develop();

    // Two settled edits (each a finished "drag").
    app.develop.working_mut().exposure = 1.0;
    app.commit_edit();
    app.develop.working_mut().contrast = 50.0;
    app.commit_edit();

    // Undo peels them back in order.
    app.undo();
    assert_eq!(app.develop.working().contrast, 0.0);
    assert_eq!(app.develop.working().exposure, 1.0);
    app.undo();
    assert_eq!(app.develop.working().exposure, 0.0);

    // Redo re-applies, and the result persists to the catalog.
    app.redo();
    app.redo();
    assert_eq!(app.develop.working().contrast, 50.0);
    assert_eq!(
        app.session
            .catalog
            .get(id)
            .unwrap()
            .unwrap()
            .develop
            .contrast,
        50.0
    );

    // A fresh edit after an undo discards the redo stack.
    app.undo();
    app.develop.working_mut().whites = 20.0;
    app.commit_edit();
    assert!(app.develop.history.redo.is_empty());
}

#[test]
fn drag_coalesces_into_one_undo_step() {
    let (mut app, _id) = app_in_develop();

    // Several mid-drag changes with no settle between them...
    app.develop.working_mut().exposure = 0.2;
    app.develop.working_mut().exposure = 0.5;
    app.develop.working_mut().exposure = 0.9;
    // ...then the drag is released.
    app.commit_edit();

    assert_eq!(
        app.develop.history.undo.len(),
        1,
        "one drag = one undo step"
    );
    app.undo();
    assert_eq!(app.develop.working().exposure, 0.0);
}

#[test]
fn explicit_develop_actions_each_append_one_truthful_event() {
    let (mut app, _) = app_in_develop();
    let baseline = app.develop.develop_history.len();

    app.develop.working_mut().crop = Some(Crop {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
        angle: 0.0,
    });
    app.stage_working(DevelopAction::Crop);
    app.commit_edit();
    app.apply_orientation_delta(Orientation::Rotate90);
    app.develop
        .working_mut()
        .masks
        .push(Mask::from_geometry(default_linear_geometry()));
    app.stage_working(DevelopAction::Mask);
    app.commit_edit();
    app.develop
        .replace_working(DevelopSettings::default(), &mut app.canvas);
    app.stage_working(DevelopAction::Reset);
    app.commit_edit();
    app.undo();
    app.redo();

    let keys: Vec<_> = app
        .develop
        .develop_history
        .iter()
        .take(6)
        .map(|entry| entry.action_key.as_str())
        .collect();
    assert_eq!(
        keys,
        ["redo", "undo", "reset", "mask", "rotate_right", "crop"]
    );
    assert_eq!(app.develop.develop_history.len(), baseline + 6);
    assert_eq!(app.develop.working(), &DevelopSettings::default());
    // This test never switches Develop versions, so Primary is still the
    // active version — asserting through `active_develop_version` (what
    // the real app now reads via `sync_working`/`persist_working`, #276)
    // rather than `primary_version` keeps this test honest about the
    // actual code path instead of a coincidentally-equal fallback.
    assert_eq!(
        app.session
            .catalog
            .active_develop_version(app.develop.working_id.unwrap())
            .unwrap()
            .develop,
        *app.develop.working()
    );
}

#[test]
fn history_survives_photo_switch_and_file_backed_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("history.sqlite");
    let first_id;
    {
        let catalog = Catalog::open(&db).unwrap();
        first_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
        let second_id = catalog.insert_asset(&fake_asset_n(1)).unwrap();
        let mut app = RpeApp::new(catalog);
        app.session.set_active(first_id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.develop.working_mut().exposure = 1.25;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        assert_eq!(app.develop.develop_history.len(), 2);

        app.session.set_active(second_id);
        app.sync_working();
        assert_eq!(app.develop.working().exposure, 0.0);
        app.session.set_active(first_id);
        app.sync_working();
        assert_eq!(app.develop.working().exposure, 1.25);
        assert_eq!(app.develop.develop_history.len(), 2);
    }

    let catalog = Catalog::open(&db).unwrap();
    let mut reopened = RpeApp::new(catalog);
    reopened.session.set_active(first_id);
    reopened.session.enter_module(Module::Develop);
    reopened.sync_working();
    assert_eq!(reopened.develop.working().exposure, 1.25);
    assert_eq!(reopened.develop.develop_history.len(), 2);
    assert_eq!(reopened.develop.develop_history[0].label, "Exposure +1.25");
    assert!(
        reopened.develop.history.undo.is_empty(),
        "redo is session-only"
    );
}

#[test]
fn restoring_older_history_appends_and_restores_the_complete_state() {
    let (mut app, _) = app_in_develop();
    let crop = Crop {
        x: 0.125,
        y: 0.25,
        width: 0.5,
        height: 0.5,
        angle: 4.0,
    };
    app.develop.working_mut().crop = Some(crop);
    app.develop.working_mut().orientation = Some(Orientation::Rotate90);
    app.develop
        .working_mut()
        .masks
        .push(Mask::from_geometry(default_radial_geometry()));
    app.stage_working(DevelopAction::Mask);
    app.commit_edit();
    let source_id = app.develop.develop_history[0].id;

    app.develop
        .replace_working(DevelopSettings::default(), &mut app.canvas);
    app.stage_working(DevelopAction::Reset);
    app.commit_edit();
    let later_id = app.develop.develop_history[0].id;
    let before = app.develop.develop_history.len();

    app.restore_history_entry(source_id);
    assert_eq!(app.develop.develop_history.len(), before + 1);
    assert_eq!(app.develop.develop_history[0].action_key, "restore_history");
    assert_eq!(
        app.develop.develop_history[0].source_history_id,
        Some(source_id)
    );
    assert!(app
        .develop
        .develop_history
        .iter()
        .any(|entry| entry.id == later_id));
    assert_eq!(app.develop.working().crop, Some(crop));
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(app.develop.working().masks.len(), 1);
    assert_eq!(&app.develop.history.settled, app.develop.working());
}

#[test]
fn catalog_error_is_visible_and_does_not_advance_settled_or_cache() {
    let (mut app, id) = app_in_develop();
    let settled = app.develop.history.settled.clone();
    let history_len = app.develop.develop_history.len();
    app.develop.working_mut().exposure = 2.0;
    app.stage_working(DevelopAction::Auto);
    assert_eq!(app.asset(id).unwrap().develop.exposure, 2.0);

    app.session.catalog.remove_asset(id).unwrap();
    app.commit_edit();

    assert_eq!(
        app.develop.working().exposure,
        2.0,
        "working remains retryable"
    );
    assert_eq!(app.develop.history.settled, settled);
    assert!(app.develop.history.undo.is_empty());
    assert_eq!(app.develop.develop_history.len(), history_len);
    assert_eq!(app.asset(id).unwrap().develop, settled);
    assert!(app.status.contains("Couldn't save Develop edit"));
    assert!(app.status.contains("retry"));
}
/// A [`fake_asset`] variant at a distinct path/hash so several can coexist
/// in one catalog (import dedups on both).
fn fake_asset_n(n: usize) -> NewAsset {
    let mut a = fake_asset();
    a.path = format!("/photos/{n}.arw").into();
    a.filename = format!("{n}.arw");
    a.content_hash = format!("hash-{n}");
    a
}

fn app_with_asset_path(path: &Path) -> (RpeApp, rpe_catalog::AssetId) {
    let cat = Catalog::open_in_memory().unwrap();
    let mut asset = fake_asset();
    asset.path = path.to_path_buf();
    asset.filename = path.file_name().unwrap().to_string_lossy().into_owned();
    asset.content_hash = "path-specific-hash".into();
    let id = cat.insert_asset(&asset).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.set_active(id);
    app.sync_working();
    (app, id)
}

/// An app in Develop with `n` photos, active on the first.
fn app_with_photos(n: usize) -> (RpeApp, Vec<rpe_catalog::AssetId>) {
    let cat = Catalog::open_in_memory().unwrap();
    let ids: Vec<_> = (0..n)
        .map(|i| cat.insert_asset(&fake_asset_n(i)).unwrap())
        .collect();
    let mut app = RpeApp::new(cat);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    (app, ids)
}

#[test]
fn the_ai_select_menu_offers_every_target_in_the_new_mask_row() {
    // The menu is the only way to reach an AI selection now that the
    // Subject/Background buttons are gone (#236), so pin that opening it
    // really lists all eight entries. Deliberately does not *click* one: a
    // click starts the real worker, which would fetch a 187 MB model before
    // it could fail on the fake asset's path.
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.masking_controls(ui), app);
    harness.set_size(egui::vec2(400.0, 700.0));
    harness.run();

    // The entries live in a popup, so the menu must be opened first.
    harness.get_by_label("AI Select ⏷").click();
    harness.run();

    for ai in subject_select::AiTarget::ALL {
        harness.get_by_label(ai.label());
    }
    assert!(
        !harness.state().subject.is_busy(),
        "opening the menu must not start a job"
    );
}

#[test]
fn a_labeled_raster_shows_its_target_in_the_mask_list() {
    // The mask list used to hardcode "Subject" for every raster; now it
    // names the selection that baked it, and still says "Subject" for
    // pre-#236 catalogs that carry no source.
    let cov = [1.0f32, 0.0];
    assert_eq!(
        geometry_label(&MaskGeometry::raster_from_coverage_with_source(
            2,
            1,
            &cov,
            Some(rpe_core::RasterSource::Sky),
        )),
        "Sky"
    );
    assert_eq!(
        geometry_label(&MaskGeometry::raster_from_coverage_with_source(
            2,
            1,
            &cov,
            Some(rpe_core::RasterSource::Building),
        )),
        "Building"
    );
    assert_eq!(
        geometry_label(&MaskGeometry::raster_from_coverage(2, 1, &cov)),
        "Subject",
        "a sourceless raster predates targets and was a Subject selection"
    );
}

#[test]
fn img_uv_inverts_the_image_rect() {
    // Screen point -> normalized frame coord, the inverse of the image
    // rect the preview paints under (any) zoom/pan.
    let r = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
    assert_eq!(img_uv(r, egui::pos2(10.0, 20.0)), [0.0, 0.0]);
    assert_eq!(img_uv(r, egui::pos2(210.0, 120.0)), [1.0, 1.0]);
    assert_eq!(img_uv(r, egui::pos2(110.0, 70.0)), [0.5, 0.5]);
    // Off-image is allowed (a stroke may spill past the frame edge).
    let uv = img_uv(r, egui::pos2(0.0, 0.0));
    assert!(uv[0] < 0.0 && uv[1] < 0.0);
}

#[test]
fn oriented_from_view_inverts_the_view_crop() {
    // #270: `view.final_dims(ow, oh)` must recover the displayed `full`
    // size `oriented_from_view` was derived from — the self-consistency
    // the mask-anchor mapping relies on.
    let view = Crop {
        x: 0.1,
        y: 0.2,
        width: 0.5,
        height: 0.3,
        angle: 0.0,
    };
    let full = egui::vec2(320.0, 240.0);
    let (ow, oh) = oriented_from_view(full, view);
    let recovered = view.final_dims(ow, oh);
    assert!(
        (recovered.0 - full.x).abs() < 1e-3 && (recovered.1 - full.y).abs() < 1e-3,
        "recovered {recovered:?}, expected {full:?}"
    );
}

#[test]
fn new_components_are_anchored_to_the_current_crop() {
    // #270: every authoring site anchors a fresh component to the crop
    // active right now, so a mask created and re-cropped in the same
    // session (before any save) is fixed too, not just a loaded catalog.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    let crop = Crop {
        x: 0.1,
        y: 0.05,
        width: 0.7,
        height: 0.6,
        angle: 3.0,
    };
    app.develop.working_mut().crop = Some(crop);

    app.add_geometry_mask(default_linear_geometry());
    assert_eq!(
        app.develop.working_mut().masks[0].components[0].anchor,
        Some(crop),
        "add_geometry_mask must anchor to the current crop"
    );

    app.add_component(default_radial_geometry(), CombineOp::Add);
    let ci = app.develop.working_mut().masks[0].components.len() - 1;
    assert_eq!(
        app.develop.working_mut().masks[0].components[ci].anchor,
        Some(crop),
        "add_component must anchor to the current crop"
    );
}

#[test]
fn handle_drag_lands_on_content_for_a_component_anchored_under_an_older_crop() {
    // #270: a component authored under crop A must still take a handle
    // drag onto the correct *content* position after the current crop
    // moves to B — the drag's display-space uv maps through the anchor,
    // not straight into the geometry.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry());
    let anchor = app.develop.working_mut().masks[0].components[0]
        .anchor
        .expect("just-authored component is anchored");
    assert_eq!(anchor, Crop::default(), "authored at the full-frame crop");

    // Re-crop after authoring: tighter and aspect-changed vs. the anchor.
    let view = Crop {
        x: 0.25,
        y: 0.0,
        width: 0.5,
        height: 0.5,
        angle: 0.0,
    };
    app.develop.working_mut().crop = Some(view);

    let full = egui::vec2(400.0, 300.0);
    let display_uv = [0.5, 0.5]; // the point the user actually clicked
    let anchor_uv = app.to_anchor_uv(display_uv, full);
    app.drag_mask_handle(MaskHandle::LinearStart, anchor_uv);

    let MaskGeometry::Linear { start, .. } =
        app.develop.working_mut().masks[0].components[0].geometry
    else {
        panic!("expected Linear geometry");
    };
    assert_eq!(start, anchor_uv, "drag writes the anchor-space coordinate");

    // That anchor-space coordinate must map back to the exact content
    // point the user clicked, through the current view.
    let (ow, oh) = oriented_from_view(full, view);
    let back_to_display = anchor.remap_uv(&view, start, ow, oh);
    assert!(
        (back_to_display[0] - display_uv[0]).abs() < 1e-4
            && (back_to_display[1] - display_uv[1]).abs() < 1e-4,
        "handle must land on the clicked content point: {back_to_display:?}"
    );
}

#[test]
fn overlay_cache_invalidates_when_the_crop_changes() {
    // #270: the overlay's coverage now depends on the view crop, so a
    // crop change alone — the mask value itself unchanged — must still
    // invalidate the cached texture rather than serving a stale one.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry());
    let id = app.session.active_id().expect("active test asset");
    let path = app.asset(id).expect("test asset").path.clone();
    let version = app
        .develop
        .working_version
        .expect("sync_working loaded a version");
    app.preview_state.preview_mut().seed_mask_coverage_for_test(
        id,
        version,
        &path,
        0,
        RenderedMaskCoverage {
            width: 2,
            height: 2,
            coverage: vec![1.0; 4],
        },
    );

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 150.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect);
        },
        app,
    );
    harness.step();

    let view_a = harness
        .state()
        .mask_edit()
        .and_then(|e| e.overlay.as_ref())
        .map(|o| o.view)
        .expect("overlay must build on the first frame");
    assert_eq!(view_a, Crop::default(), "starts at the identity crop");

    // Change the crop; the mask itself is untouched.
    let new_crop = Crop {
        x: 0.1,
        y: 0.1,
        width: 0.6,
        height: 0.5,
        angle: 0.0,
    };
    harness.state_mut().develop.working_mut().crop = Some(new_crop);
    harness.step();

    let view_b = harness
        .state()
        .mask_edit()
        .and_then(|e| e.overlay.as_ref())
        .map(|o| o.view)
        .expect("overlay must still exist");
    assert_eq!(
        view_b, new_crop,
        "overlay cache must rebuild against the new view crop"
    );
}

#[test]
fn middle_drag_delta_pans_only_with_middle_down_over_the_preview() {
    let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 150.0));
    let inside = egui::pos2(100.0, 75.0);
    let outside = egui::pos2(400.0, 75.0);
    let delta = egui::vec2(12.0, -8.0);

    // Middle held, pointer over the preview -> pans by the frame delta.
    assert_eq!(
        middle_drag_delta(true, Some(inside), area, delta),
        delta,
        "middle-drag over the preview pans"
    );
    // No middle button -> no pan (so a primary paint drag never pans).
    assert_eq!(
        middle_drag_delta(false, Some(inside), area, delta),
        egui::Vec2::ZERO,
        "primary/no-button drag does not pan"
    );
    // Pointer off the preview -> no pan.
    assert_eq!(
        middle_drag_delta(true, Some(outside), area, delta),
        egui::Vec2::ZERO,
        "middle-drag off the preview does not pan"
    );
    // No pointer position -> no pan.
    assert_eq!(middle_drag_delta(true, None, area, delta), egui::Vec2::ZERO);
}

#[test]
fn painting_after_zoom_and_pan_maps_to_the_panned_frame() {
    // The AC's core: with the view zoomed in and then panned (as a middle
    // drag does), a brush press at a fixed screen point must map to the
    // normalized frame coord under the *panned* image rect — and panning
    // must actually move that mapping.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
    let full = egui::vec2(400.0, 300.0);
    let ppp = 1.0;
    let screen = egui::pos2(200.0, 150.0); // viewport center

    // Fit first (caches the frame so zoom_by/pan have geometry to work with),
    // then zoom to 200%.
    app.preview_state.zoom_mut().image_rect(viewport, full, ppp);
    app.preview_state.zoom_mut().zoom_by(2.0, None);
    let zoomed_rect = app.preview_state.zoom_mut().image_rect(viewport, full, ppp);
    assert!(!app.preview_state.zoom().is_fit(), "zoomed in");
    let before_center = app.preview_state.zoom().center();
    let uv_before = img_uv(zoomed_rect, screen);

    // Pan right/down by (40, 30) points — the same call the middle-drag makes.
    app.preview_state.zoom_mut().pan(egui::vec2(40.0, 30.0));
    let panned_rect = app.preview_state.zoom_mut().image_rect(viewport, full, ppp);

    // The pan shifted the pinned center and moved the image rect on screen.
    assert_ne!(
        app.preview_state.zoom().center(),
        before_center,
        "pan moved the view"
    );
    assert!(
        (panned_rect.left() - zoomed_rect.left() - 40.0).abs() < 0.5
            && (panned_rect.top() - zoomed_rect.top() - 30.0).abs() < 0.5,
        "image rect tracked the pan delta"
    );

    // A brush press at the same screen point now lands at a different, and
    // correct, normalized coord — proving painting tracks the pan.
    app.brush_begin(panned_rect, screen);
    let landed = brush_strokes(&app, 0)[0].points[0].pos;
    assert_eq!(landed, img_uv(panned_rect, screen));
    assert_ne!(
        landed, uv_before,
        "the same screen point maps differently after panning"
    );
}

/// The first component's strokes, or a panic if it isn't a brush.
fn brush_strokes(app: &RpeApp, idx: usize) -> &[BrushStroke] {
    match &app.develop.working().masks[idx].components[0].geometry {
        MaskGeometry::Brush { strokes } => strokes,
        _ => panic!("expected a brush component"),
    }
}

#[test]
fn a_brush_stroke_creates_the_mask_and_lands_as_one_undo_step() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    assert!(
        app.develop.working().masks.is_empty(),
        "no mask until the first stroke"
    );

    // A press+drag over a 100x100 image, then release.
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(60.0, 50.0));
    app.brush_extend(r, egui::pos2(70.0, 50.0));

    // One mask, one stroke, three samples mapped to normalized coords.
    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the first stroke created a mask"
    );
    assert_eq!(app.mask_edit().unwrap().active, Some(0));
    let strokes = brush_strokes(&app, 0);
    assert_eq!(strokes.len(), 1, "one stroke");
    assert_eq!(strokes[0].points.len(), 3, "three samples");
    assert_eq!(strokes[0].points[0].pos, [0.5, 0.5]);
    assert_eq!(strokes[0].points[2].pos, [0.7, 0.5]);
    // Brush params were captured onto the stroke.
    assert_eq!(strokes[0].size, BrushParams::default().size);

    // Releasing the pointer commits the whole stroke as a single undo step.
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        1,
        "the stroke is one undo step"
    );

    // Undo removes the stroke (and the mask created with it); the session
    // re-points to "no active mask".
    app.undo();
    assert!(
        app.develop.working().masks.is_empty(),
        "undo removed the stroke+mask"
    );
    assert_eq!(app.mask_edit().unwrap().active, None);

    // A local-adjustment edit on a mask is its own undo step.
    app.redo();
    assert_eq!(app.develop.working().masks.len(), 1);
    app.develop.working_mut().masks[0].adjustments.exposure = 1.0;
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        2,
        "the slider edit is a second step"
    );
}

#[test]
fn mask_color_and_effects_sliders_are_present() {
    // The masking panel must expose Lightroom's mask Color group and
    // Dehaze, not just tone. `slider_description_is_complete` separately
    // guarantees each of them carries a tooltip.
    use egui_kittest::kittest::{NodeT, Queryable};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    // The adjustments block only renders once a mask exists.
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(55.0, 50.0));

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.masking_controls(ui), app);
    harness.set_size(egui::vec2(400.0, 1200.0));
    harness.run();
    let labels: Vec<String> = harness
        .query_all_by_role(egui::accesskit::Role::Slider)
        .filter_map(|n| n.accesskit_node().label())
        .collect();
    for want in ["Temp", "Tint", "Hue", "Dehaze"] {
        assert!(
            labels.iter().any(|l| l == want),
            "masking panel is missing the {want} slider; found {labels:?}"
        );
    }
}

#[test]
fn mask_color_slider_edit_is_one_undo_step() {
    // Same settle-per-step contract the tone sliders already have: the
    // panel's shared `changed` flag routes every new slider through one
    // `stage_working(DevelopAction::Mask)`.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(55.0, 50.0));
    app.commit_edit();
    let before = app.develop.history.undo.len();

    app.develop.working_mut().masks[0].adjustments.dehaze = 40.0;
    app.develop.working_mut().masks[0].adjustments.temp = -25.0;
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        before + 1,
        "one settle of the color/effects sliders is one undo step"
    );
}

#[test]
fn auto_mask_checkbox_applies_to_subsequent_strokes_only() {
    // AC4: ticking "Auto Mask" mid-session must not retroactively re-gate
    // strokes already painted — only strokes painted after the click carry
    // it.
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    // First stroke, painted with the brush's default (Auto Mask off)
    // params, directly — `masking_controls` only shows the brush block
    // once a brush component exists, so this must come before the
    // harness renders it.
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(55.0, 50.0));

    // Drive the real checkbox through kittest.
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.masking_controls(ui), app);
    harness.set_size(egui::vec2(400.0, 600.0));
    harness.run();
    harness.get_by_label("Auto Mask").click();
    harness.run();
    assert!(
        harness.state().mask_edit().unwrap().brush.auto_mask,
        "the checkbox click must flip the session-remembered brush param"
    );

    // Second stroke, painted after the click, through the harness's owned
    // app state.
    harness.state_mut().brush_begin(r, egui::pos2(70.0, 50.0));
    harness.state_mut().brush_extend(r, egui::pos2(75.0, 50.0));

    let strokes = brush_strokes(harness.state(), 0);
    assert_eq!(strokes.len(), 2, "two strokes painted");
    assert!(
        !strokes[0].auto_mask,
        "the first stroke predates the checkbox click"
    );
    assert!(
        strokes[1].auto_mask,
        "the second stroke was painted after ticking Auto Mask"
    );
}

#[test]
fn one_click_starts_a_linear_mask_without_a_brush_detour() {
    // From a cold develop panel (no mask session), the Linear entry enters
    // masking AND creates the gradient in a single action — no Brush click.
    let (mut app, _ids) = app_with_photos(1);
    assert!(app.mask_edit().is_none(), "cold panel: not masking");
    assert!(app.develop.working().masks.is_empty());

    app.start_geometry_mask(default_linear_geometry());

    assert!(app.mask_edit().is_some(), "entered masking");
    assert_eq!(app.develop.working().masks.len(), 1, "one mask created");
    assert!(
        matches!(
            app.develop.working_mut().masks[0].components[0].geometry,
            MaskGeometry::Linear { .. }
        ),
        "it is a linear gradient"
    );
    assert_eq!(
        app.mask_edit().unwrap().active,
        Some(0),
        "the new mask is selected, handles ready to drag"
    );
}

#[test]
fn one_click_starts_a_radial_mask_without_a_brush_detour() {
    let (mut app, _ids) = app_with_photos(1);
    app.start_geometry_mask(default_radial_geometry());
    assert!(app.mask_edit().is_some());
    assert_eq!(app.develop.working().masks.len(), 1);
    assert!(matches!(
        app.develop.working_mut().masks[0].components[0].geometry,
        MaskGeometry::Radial { .. }
    ));
    assert_eq!(app.mask_edit().unwrap().active, Some(0));
}

#[test]
fn brush_entry_still_starts_an_empty_paintable_session() {
    // Brush entry keeps its old behavior: enter masking, but create no mask
    // until the first stroke.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some(), "entered masking");
    assert!(
        app.develop.working().masks.is_empty(),
        "no mask until the first brush stroke"
    );
}

#[test]
fn one_click_gradient_entry_is_a_noop_while_cropping() {
    // Crop owns the pointer and is mutually exclusive with masking, so the
    // gradient entry must not open masking or create a mask mid-crop.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_crop_mode();
    assert!(app.crop_edit().is_some());
    app.start_geometry_mask(default_linear_geometry());
    assert!(app.mask_edit().is_none(), "still cropping, not masking");
    assert!(
        app.develop.working().masks.is_empty(),
        "no mask created mid-crop"
    );
}

/// A tiny baked raster standing in for a real inference result.
fn subject_raster() -> MaskGeometry {
    MaskGeometry::raster_from_coverage(2, 2, &[1.0, 0.0, 0.0, 1.0])
}

fn subject_target(
    asset: rpe_catalog::AssetId,
    kind: subject_select::SubjectTargetKind,
) -> subject_select::SubjectTarget {
    subject_select::SubjectTarget {
        asset,
        kind,
        op: CombineOp::Add,
        ai: subject_select::AiTarget::Subject,
        anchor: Crop::default(),
    }
}

#[test]
fn select_subject_result_lands_as_a_new_mask_and_one_undo_step() {
    let (mut app, ids) = app_with_photos(1);
    app.enter_mask_mode();

    // Hand-driven worker: the test injects the outcome, no thread/model.
    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::NewMask,
    ));
    app.subject = selector;
    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the raster landed as a mask"
    );
    assert!(matches!(
        app.develop.working_mut().masks[0].components[0].geometry,
        MaskGeometry::Raster { .. }
    ));
    assert_eq!(
        app.mask_edit().unwrap().active,
        Some(0),
        "the new mask is selected"
    );
    app.commit_edit();
    assert_eq!(app.develop.history.undo.len(), 1, "one undo step");
    app.undo();
    assert!(
        app.develop.working().masks.is_empty(),
        "undo removes the subject mask"
    );
}

#[test]
fn select_subject_attaches_to_the_target_mask_even_when_not_active() {
    let (mut app, ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_brush_mask(); // mask 0 — the subject target
    app.add_brush_mask(); // mask 1 — becomes active
    assert_eq!(app.mask_edit().unwrap().active, Some(1));

    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::AddToMask(0),
    ));
    app.subject = selector;
    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert_eq!(
        app.develop.working_mut().masks[0].components.len(),
        2,
        "the raster joined mask 0"
    );
    assert!(matches!(
        app.develop.working_mut().masks[0].components[1].geometry,
        MaskGeometry::Raster { .. }
    ));
    assert_eq!(
        app.develop.working_mut().masks[1].components.len(),
        1,
        "mask 1 untouched"
    );
    assert_eq!(
        app.mask_edit().unwrap().active,
        Some(1),
        "selection stays where the user is"
    );
}

#[test]
fn select_subject_for_a_left_photo_is_discarded() {
    let (mut app, ids) = app_with_photos(2);
    app.enter_mask_mode();

    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::NewMask,
    ));
    app.subject = selector;
    // The user moves to another photo while inference runs.
    app.session.set_active(ids[1]);
    app.sync_working();

    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert!(
        app.develop.working().masks.is_empty(),
        "a stale result must not attach to the wrong photo"
    );
    assert!(app.status.contains("discarded"), "the drop is surfaced");
}

#[test]
fn select_subject_falls_back_to_a_new_mask_when_the_target_mask_is_gone() {
    let (mut app, ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_brush_mask();

    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::AddToMask(0),
    ));
    app.subject = selector;
    app.delete_active_mask(); // target vanishes mid-flight

    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the result lands as a fresh mask instead of being dropped"
    );
    assert!(matches!(
        app.develop.working_mut().masks[0].components[0].geometry,
        MaskGeometry::Raster { .. }
    ));
}

#[test]
fn select_subject_failure_surfaces_in_the_panel() {
    let (mut app, ids) = app_with_photos(1);
    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::NewMask,
    ));
    app.subject = selector;
    tx.send(subject_select::SubjectMsg::Failed("download failed".into()))
        .unwrap();
    app.pump_subject_select();
    assert_eq!(app.subject_error.as_deref(), Some("download failed"));
    assert!(app.develop.working().masks.is_empty());
}

#[test]
fn entering_crop_cancels_masking() {
    // Locks the exclusivity of crop and masking. This is now structural —
    // `CanvasMode::Crop` has nowhere to keep a `MaskEdit` — but the test stays
    // as a behavioral guard on the entry path.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.enter_crop_mode();
    assert!(app.mask_edit().is_none(), "entering crop leaves masking");
    assert!(app.crop_edit().is_some());
}

#[test]
fn switching_to_before_after_cancels_masking() {
    // Any comparison that leaves the plain after-view exits masking: the
    // Single "show before" toggle and the Wipe/Split shells.
    let (mut app, _ids) = app_with_photos(1);

    // Single-shell "show before" toggle.
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.toggle_before();
    assert!(app.mask_edit().is_none(), "showing before exits masking");
    assert!(app.preview_state.before_after().toggled_before);
    // Toggling back to after does not re-enter masking.
    app.toggle_before();
    assert!(
        app.mask_edit().is_none(),
        "toggling after stays out of masking"
    );

    // Wipe shell.
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.set_comparison_shell(ComparisonShell::Wipe);
    assert!(app.mask_edit().is_none(), "wipe exits masking");
    assert_eq!(
        app.preview_state.before_after().shell,
        ComparisonShell::Wipe
    );

    // Split shell.
    app.set_comparison_shell(ComparisonShell::Single);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.set_comparison_shell(ComparisonShell::Split);
    assert!(app.mask_edit().is_none(), "split exits masking");
}

#[test]
fn entering_masking_resets_the_comparison_to_after() {
    // The inverse exclusivity: entering masking from any compare state snaps
    // back to the plain edited view, so the mask overlay isn't drawn over a
    // before/compare image.
    let (mut app, _ids) = app_with_photos(1);

    app.preview_state
        .before_after_mut()
        .set_shell(ComparisonShell::Wipe);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    assert_eq!(
        app.preview_state.before_after().shell,
        ComparisonShell::Single,
        "masking resets to Single shell"
    );

    app.exit_mask_mode();
    app.preview_state.before_after_mut().toggled_before = true;
    app.enter_mask_mode();
    assert!(
        !app.preview_state.before_after().toggled_before,
        "masking resets to the after-view"
    );
}

#[test]
fn toggle_before_is_a_noop_outside_the_single_shell() {
    // Wipe/Split have no "show before" toggle; the keymap action must not
    // flip a hidden toggled_before while a compare shell is active.
    let (mut app, _ids) = app_with_photos(1);
    app.preview_state
        .before_after_mut()
        .set_shell(ComparisonShell::Wipe);
    app.toggle_before();
    assert!(
        !app.preview_state.before_after().toggled_before,
        "no toggle outside Single"
    );
    assert_eq!(
        app.preview_state.before_after().shell,
        ComparisonShell::Wipe
    );
}

#[test]
fn brush_extend_skips_near_duplicate_samples() {
    // A held-still pointer must not bloat the stroke: samples closer than
    // MIN_STROKE_STEP to the last one are dropped.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 1000.0));
    app.brush_begin(r, egui::pos2(500.0, 500.0));
    app.brush_extend(r, egui::pos2(500.5, 500.0)); // 0.0005 normalized: dropped
    assert_eq!(
        brush_strokes(&app, 0)[0].points.len(),
        1,
        "duplicate dropped"
    );
    app.brush_extend(r, egui::pos2(560.0, 500.0)); // 0.06 normalized: kept
    assert_eq!(brush_strokes(&app, 0)[0].points.len(), 2, "real move kept");
}

#[test]
fn a_pointer_drag_over_the_preview_paints_the_active_mask() {
    // Drive real egui pointer events through the actual masking-mode
    // interaction (screen -> uv, drag_started/extend wiring), the outermost
    // headlessly drivable surface for the brush.
    use egui::{Event, PointerButton};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect);
        },
        app,
    );

    // Press and hold, then drag across, then release — one event group per
    // frame so the button-down state persists across steps (egui remembers
    // it until the release), exercising begin -> extend -> stop.
    let press = |pressed, p: egui::Pos2| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    harness.event(press(true, egui::pos2(40.0, 100.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(90.0, 100.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(140.0, 100.0)));
    harness.step();
    harness.event(press(false, egui::pos2(140.0, 100.0)));
    harness.step();

    let app = harness.state();
    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the drag created a mask"
    );
    let strokes = brush_strokes(app, 0);
    assert_eq!(strokes.len(), 1, "one stroke for the drag");
    assert!(
        strokes[0].points.len() >= 2,
        "begin + at least one extend, got {}",
        strokes[0].points.len()
    );
    // First sample maps (40,100) on the 200x200 rect to (0.2, 0.5).
    assert!((strokes[0].points[0].pos[0] - 0.2).abs() < 1e-4);
    assert!((strokes[0].points[0].pos[1] - 0.5).abs() < 1e-4);
    // The pointer is up again, so painting stopped.
    assert!(!app.mask_edit().unwrap().painting);
}

#[test]
fn gradient_handle_drags_move_the_geometry() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    // Linear: dragging an endpoint moves only it (the new mask is active).
    app.add_geometry_mask(default_linear_geometry());
    app.drag_mask_handle(MaskHandle::LinearEnd, [0.8, 0.9]);
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Linear { start, end } => {
            assert_eq!(*start, [0.5, 0.35], "start untouched");
            assert_eq!(*end, [0.8, 0.9], "end followed the handle");
        }
        _ => panic!("expected a linear component"),
    }

    // Radial: center translates; an edge handle resizes that axis' radius.
    app.add_geometry_mask(default_radial_geometry());
    app.drag_mask_handle(MaskHandle::RadialCenter, [0.3, 0.4]);
    app.drag_mask_handle(MaskHandle::RadialEdgeX, [0.55, 0.4]);
    match &app.develop.working_mut().masks[1].components[0].geometry {
        MaskGeometry::Radial { center, radius, .. } => {
            assert_eq!(*center, [0.3, 0.4]);
            assert!((radius[0] - 0.25).abs() < 1e-6, "rx = |0.55-0.30|");
            assert!((radius[1] - 0.3).abs() < 1e-6, "ry untouched");
        }
        _ => panic!("expected a radial component"),
    }

    // Combine: add a subtract component to mask 1 and confirm it lands with
    // the op preset (issue #267).
    app.add_component(empty_brush_geometry(), CombineOp::Subtract);
    assert_eq!(app.develop.working_mut().masks[1].components.len(), 2);
    assert_eq!(app.mask_edit().unwrap().active_component, 1);
    assert_eq!(
        app.develop.working_mut().masks[1].components[1].op,
        CombineOp::Subtract,
        "the tool row's op preset lands on the component"
    );
}

#[test]
fn linear_move_handle_translates_both_endpoints() {
    // The midpoint pin (issue: better "move entire mask" for gradients):
    // dragging it shifts start and end by the same delta, so the
    // gradient's direction and length are unchanged.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // start [0.5,0.35], end [0.5,0.65]

    let handles = mask_handles(&app.develop.working_mut().masks[0].components[0].geometry);
    let mid = handles
        .iter()
        .find(|(h, _)| *h == MaskHandle::LinearMove)
        .map(|(_, uv)| *uv)
        .expect("linear gradient exposes a move handle");
    assert_eq!(mid, [0.5, 0.5], "move handle starts at the midpoint");

    // Drag the move handle by (0.2, -0.1): both endpoints follow by the
    // same delta.
    app.drag_mask_handle(MaskHandle::LinearMove, [mid[0] + 0.2, mid[1] - 0.1]);
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Linear { start, end } => {
            assert!((start[0] - 0.7).abs() < 1e-6 && (start[1] - 0.25).abs() < 1e-6);
            assert!((end[0] - 0.7).abs() < 1e-6 && (end[1] - 0.55).abs() < 1e-6);
            // The vector between them (direction + length) is unchanged.
            assert!((end[0] - start[0]).abs() < 1e-6);
            assert!((end[1] - start[1] - 0.3).abs() < 1e-6);
        }
        _ => panic!("expected a linear component"),
    }
}

#[test]
fn radial_feather_handle_sets_feather_from_drop_position() {
    // The feather handle (issue: draggable feathering like Lightroom):
    // dropping it at the center maxes feather out, dropping it past the
    // outer edge zeroes it, and a mid-ring drop lands in between —
    // regardless of where on the handle you actually grabbed.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3], feather 0.5

    app.drag_mask_handle(MaskHandle::RadialFeather, [0.5, 0.5]);
    let feather = |app: &RpeApp| match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { feather, .. } => *feather,
        _ => panic!("expected a radial component"),
    };
    assert!(
        (feather(&app) - 1.0).abs() < 1e-6,
        "dropped at center: full feather"
    );

    app.drag_mask_handle(MaskHandle::RadialFeather, [0.8, 0.5]); // exactly on the outer edge (d=1)
    assert!(
        feather(&app).abs() < 1e-6,
        "dropped on the outer edge: no feather"
    );

    app.drag_mask_handle(MaskHandle::RadialFeather, [0.65, 0.5]); // halfway to the edge (d=0.5)
    assert!(
        (feather(&app) - 0.5).abs() < 1e-3,
        "dropped halfway: feather ~0.5, got {}",
        feather(&app)
    );
}

#[test]
fn dragging_inside_a_radial_body_moves_the_whole_mask() {
    // Grabbing anywhere inside the ellipse — not just the tiny center
    // dot — moves the whole mask (issue: better "move entire mask"),
    // and it translates by the exact pointer delta rather than
    // recentering under wherever was first clicked.
    use egui::{Event, PointerButton};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3]

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect);
        },
        app,
    );
    let press = |pressed, p: egui::Pos2| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    // Grab off-center at uv (0.6, 0.5) = screen (120, 100) — inside the
    // ellipse (center (100,100), rx=ry=60px) but nowhere near any named
    // handle — and drag by (20, 10) px = uv (0.1, 0.05).
    harness.event(press(true, egui::pos2(120.0, 100.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(140.0, 110.0)));
    harness.step();
    harness.event(press(false, egui::pos2(140.0, 110.0)));
    harness.step();

    let app = harness.state();
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { center, .. } => {
            assert!(
                (center[0] - 0.6).abs() < 0.02 && (center[1] - 0.55).abs() < 0.02,
                "center translated by the drag delta (0.1, 0.05), got {center:?}"
            );
        }
        _ => panic!("expected a radial mask"),
    }
    assert!(
        app.mask_edit().unwrap().body_drag.is_none(),
        "body drag released"
    );
}

#[test]
fn rotating_the_radial_handle_tilts_the_ellipse_and_moves_its_handles() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3]

    // Drag the rotation handle straight right of center: that points the
    // handle (which starts straight up) 90° clockwise in normalized space.
    app.drag_mask_handle(MaskHandle::RadialRotate, [0.8, 0.5]);
    let angle = match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { angle, .. } => *angle,
        _ => panic!("expected a radial component"),
    };
    assert!(
        (angle - 90.0).abs() < 1e-3,
        "cursor to the right ⇒ 90°, got {angle}"
    );

    // The edge/rotate handles track the tilt: RadialEdgeX (unrotated at
    // [cx+rx, cy]) rotates to [cx, cy+rx] once the ellipse turns 90°.
    let handles = mask_handles(&app.develop.working_mut().masks[0].components[0].geometry);
    let edge_x = handles
        .iter()
        .find(|(h, _)| *h == MaskHandle::RadialEdgeX)
        .map(|(_, uv)| *uv)
        .expect("radial has an X edge handle");
    assert!(
        (edge_x[0] - 0.5).abs() < 1e-3 && (edge_x[1] - 0.8).abs() < 1e-3,
        "rotated X edge handle sits at [0.5, 0.8], got {edge_x:?}"
    );

    // Resizing still works at a tilt: dragging the (now vertical) X edge
    // handle sets rx from the projection onto the rotated x-axis.
    app.drag_mask_handle(MaskHandle::RadialEdgeX, [0.5, 0.9]);
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { radius, .. } => {
            assert!(
                (radius[0] - 0.4).abs() < 1e-3,
                "rx = |0.9-0.5| along tilted axis"
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn components_add_select_and_delete() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // mask 0, component 0
    app.add_component(default_radial_geometry(), CombineOp::Add); // component 1 (active)
    app.add_component(empty_brush_geometry(), CombineOp::Add); // component 2 (active)
    assert_eq!(app.develop.working_mut().masks[0].components.len(), 3);
    assert_eq!(app.mask_edit().unwrap().active_component, 2);
    assert_eq!(app.active_mask_component(), Some((0, 2)));

    // Deleting the active component falls back to the previous one.
    app.delete_active_component();
    assert_eq!(app.develop.working_mut().masks[0].components.len(), 2);
    assert_eq!(app.mask_edit().unwrap().active_component, 1);

    // A mask always keeps at least one component.
    app.delete_active_component();
    app.delete_active_component();
    assert_eq!(app.develop.working_mut().masks[0].components.len(), 1);
}

#[test]
fn intersect_rectangle_lands_as_an_intersect_component_and_its_corners_drag() {
    // The "Intersect with: Rectangle" workflow (#267): a rectangle lands as
    // an Intersect component in one step, and its two corner handles drag.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // base component
    app.add_component(default_rect_geometry(), CombineOp::Intersect);

    let comp = &app.develop.working_mut().masks[0].components[1];
    assert_eq!(
        comp.op,
        CombineOp::Intersect,
        "op preset lands on the component"
    );
    assert!(
        matches!(comp.geometry, MaskGeometry::Rect { .. }),
        "the rectangle tool creates a Rect geometry"
    );

    // Dragging each corner moves only that corner (the rect component is
    // active after the add).
    app.drag_mask_handle(MaskHandle::RectMin, [0.1, 0.15]);
    app.drag_mask_handle(MaskHandle::RectMax, [0.9, 0.85]);
    match &app.develop.working_mut().masks[0].components[1].geometry {
        MaskGeometry::Rect { min, max, .. } => {
            assert_eq!(*min, [0.1, 0.15], "min corner followed its handle");
            assert_eq!(*max, [0.9, 0.85], "max corner followed its handle");
        }
        _ => panic!("expected a rect component"),
    }
    // Two corner handles, at the two corners.
    let handles = mask_handles(&app.develop.working_mut().masks[0].components[1].geometry);
    assert_eq!(handles.len(), 2, "rect exposes exactly two corner handles");
}

#[test]
fn a_pointer_drag_on_a_gradient_handle_moves_it() {
    // The gradient counterpart of the brush paint test: grab a linear
    // endpoint on the preview and drag it, through the real interaction.
    use egui::{Event, PointerButton};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // end at [0.5, 0.65]

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect);
        },
        app,
    );
    let press = |pressed, p: egui::Pos2| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    // The end handle sits at (0.5, 0.65)·200 = (100, 130). Grab and drag it
    // to (150, 40) = uv (0.75, 0.2).
    harness.event(press(true, egui::pos2(100.0, 130.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(150.0, 40.0)));
    harness.step();
    harness.event(press(false, egui::pos2(150.0, 40.0)));
    harness.step();

    let app = harness.state();
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Linear { start, end } => {
            assert_eq!(*start, [0.5, 0.35], "start untouched");
            assert!(
                (end[0] - 0.75).abs() < 0.02 && (end[1] - 0.2).abs() < 0.02,
                "end dragged to ~(0.75, 0.2), got {end:?}"
            );
        }
        _ => panic!("expected a linear mask"),
    }
    assert!(
        app.mask_edit().unwrap().handle_drag.is_none(),
        "handle released"
    );
}

#[test]
fn remove_from_catalog_drops_rows_and_repoints_selection() {
    let (mut app, ids) = app_with_photos(4);
    app.session.select(vec![ids[0], ids[1]]);
    app.remove_from_catalog(&[ids[0], ids[1]]);

    assert_eq!(app.assets.len(), 2, "two rows dropped");
    assert!(app.asset(ids[0]).is_none());
    assert!(app.asset(ids[1]).is_none());
    let active = app.session.active_id().unwrap();
    assert!(
        app.assets.iter().any(|a| a.id == active),
        "active repoints to a surviving asset"
    );
    assert!(app.status.contains("Removed 2"));
}

#[test]
fn delete_from_disk_skips_files_on_an_unavailable_location() {
    // fake_asset_n paths (/photos/*.arw) don't exist on disk — standing in
    // for an unplugged external drive. Delete from Disk must not drop the
    // catalog rows for files it can't reach.
    let (mut app, ids) = app_with_photos(2);
    app.session.select(ids.clone());
    app.delete_from_disk(&ids);

    assert_eq!(app.assets.len(), 2, "unreachable files are never removed");
    assert!(app.status.contains("skipped"));
}

#[test]
fn export_targets_the_whole_selection_or_the_active_photo() {
    let (mut app, ids) = app_with_photos(4);

    // Multi-selection: export acts on every selected photo, snapshotted.
    app.session.select(vec![ids[1], ids[2]]);
    app.open_export_dialog();
    let dialog = app.export_flow.dialog.as_ref().expect("dialog opens");
    assert_eq!(dialog.assets, vec![ids[1], ids[2]]);

    // No selection: falls back to the active photo alone.
    app.export_flow.dialog = None;
    app.session.clear_selection();
    app.session.set_active(ids[3]);
    app.open_export_dialog();
    assert_eq!(
        app.export_flow.dialog.expect("dialog opens").assets,
        vec![ids[3]]
    );
}

#[test]
fn export_settings_use_working_for_active_and_saved_for_the_rest() {
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    // Live, unsaved edit on the active photo.
    app.develop.working_mut().exposure = 1.5;
    // A different saved recipe on the other photo.
    let other = DevelopSettings {
        contrast: 40.0,
        ..DevelopSettings::default()
    };
    app.session.catalog.update_develop(ids[1], &other).unwrap();
    app.reload_assets();

    assert_eq!(
        app.export_settings_for(ids[0]).unwrap().exposure,
        1.5,
        "active photo exports its live working edits"
    );
    assert_eq!(
        app.export_settings_for(ids[1]).unwrap().contrast,
        40.0,
        "other photos export their saved settings"
    );
}

/// A batch export must resolve *each* photo's own selected Develop version
/// (#276), not one global version or every photo's Primary — the real
/// risk this test targets is a batch path that accidentally reads a
/// shared/default version instead of the per-asset active selection.
/// `Asset.develop` is populated from the active version by the retargeted
/// catalog join (PR A / #276), so this also verifies `export_settings_for`
/// needs no version-aware code of its own — it's already correct by
/// construction as long as it reads `a.develop`.
#[test]
fn batch_export_resolves_each_photos_own_active_version() {
    let (mut app, ids) = app_with_photos(4);

    // Photo 0: create an alternative with distinct settings and select it.
    let alt0 = app.session.catalog.create_develop_version(ids[0]).unwrap();
    let alt0_settings = DevelopSettings {
        exposure: 0.7,
        ..DevelopSettings::default()
    };
    app.session
        .catalog
        .commit_develop(alt0.id, &alt0_settings, DevelopAction::Auto)
        .unwrap();

    // Photo 1: create two alternatives, select the second (non-default,
    // non-first-alternative) so this isn't accidentally passing just
    // because "the first alternative" happens to be selected.
    let _alt1_a = app.session.catalog.create_develop_version(ids[1]).unwrap();
    let alt1_b = app.session.catalog.create_develop_version(ids[1]).unwrap();
    let alt1_settings = DevelopSettings {
        contrast: 33.0,
        ..DevelopSettings::default()
    };
    app.session
        .catalog
        .commit_develop(alt1_b.id, &alt1_settings, DevelopAction::Auto)
        .unwrap();

    // Photo 2: left on Primary with its own distinct settings, to prove
    // the batch path doesn't force every photo onto an alternative either.
    let primary2_settings = DevelopSettings {
        vibrance: 12.0,
        ..DevelopSettings::default()
    };
    app.session
        .catalog
        .update_develop(ids[2], &primary2_settings)
        .unwrap();

    // The session's active photo is a distinct fourth photo, so none of
    // the three targets above is `working`-backed - this exercises the
    // batch/multi-photo export path, which reads each asset's own saved
    // `develop` (populated from its active version by PR A's join)
    // rather than the live edit buffer.
    app.session.set_active(ids[3]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.reload_assets();

    assert_eq!(
        app.export_settings_for(ids[0]).unwrap().exposure,
        0.7,
        "photo 0 exports its own selected alternative, not Primary"
    );
    assert_eq!(
        app.export_settings_for(ids[1]).unwrap().contrast,
        33.0,
        "photo 1 exports its second alternative specifically, not the first or Primary"
    );
    assert_eq!(
        app.export_settings_for(ids[2]).unwrap().vibrance,
        12.0,
        "photo 2 (still on Primary) exports its own Primary settings"
    );
}

/// #322: the filmstrip's context-menu Export must seed the dialog with
/// the resolved right-click target — not necessarily the live selection —
/// and must not disturb an existing multi-selection the way selecting
/// `ids` first (then calling `open_export_dialog`) would.
#[test]
fn open_export_dialog_for_seeds_the_dialog_without_touching_selection() {
    let (mut app, ids) = app_with_photos(3);
    app.session.select(vec![ids[0], ids[1]]);

    // Right-click an *unselected* photo: Export should act on it alone,
    // and the existing two-photo selection must survive untouched.
    let targets = app.context_menu_targets(ids[2]);
    assert_eq!(targets, vec![ids[2]]);
    app.open_export_dialog_for(targets);

    assert_eq!(
        app.export_flow
            .dialog
            .as_ref()
            .expect("dialog opens")
            .assets,
        vec![ids[2]]
    );
    assert_eq!(
        app.session.selection(),
        &[ids[0], ids[1]],
        "context-menu Export must not clobber the live selection"
    );

    // `export_settings_for` still keys off `active_id`, which
    // `open_export_dialog_for` never touches, so active-vs-saved
    // semantics hold regardless of which path opened the dialog.
    app.session.set_active(ids[2]);
    app.develop.working_mut().exposure = 2.0;
    assert_eq!(app.export_settings_for(ids[2]).unwrap().exposure, 2.0);
}

#[test]
fn unique_export_path_suffixes_collisions_and_existing_files() {
    use std::collections::HashSet;
    let dir = tempfile::tempdir().unwrap();
    let mut used = HashSet::new();

    // First claim takes the name as-is.
    let a = unique_export_path(dir.path(), "IMG.jpg", &mut used);
    assert_eq!(a, dir.path().join("IMG.jpg"));

    // A second job with the same stem (e.g. same filename from two folders)
    // is suffixed rather than overwriting the first.
    let b = unique_export_path(dir.path(), "IMG.jpg", &mut used);
    assert_eq!(b, dir.path().join("IMG-1.jpg"));

    // An existing file on disk is also avoided.
    std::fs::write(dir.path().join("PIC.jpg"), b"x").unwrap();
    let c = unique_export_path(dir.path(), "PIC.jpg", &mut used);
    assert_eq!(c, dir.path().join("PIC-1.jpg"));
}

#[test]
fn delete_from_disk_keeps_a_file_that_other_roll_frames_share() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("roll.cr3");
    std::fs::File::create(&file)
        .unwrap()
        .write_all(b"raw")
        .unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    // Two frames of one roll, both pointing at the real shared file.
    let mut ids = Vec::new();
    for f in 0..2u32 {
        let mut a = fake_asset_n(f as usize);
        a.path = file.clone();
        a.frame_index = f;
        ids.push(cat.insert_asset(&a).unwrap());
    }
    let mut app = RpeApp::new(cat);

    // Delete just the first frame: its row goes, but the shared file must
    // stay because the second frame still references it (so no trashing
    // happens and the OS Trash is never touched in this test).
    app.session.select(vec![ids[0]]);
    app.delete_from_disk(&[ids[0]]);

    assert!(app.asset(ids[0]).is_none(), "frame removed from catalog");
    assert!(app.asset(ids[1]).is_some(), "other frame kept");
    assert!(
        file.exists(),
        "shared file preserved while a frame still references it"
    );
    assert!(app.status.contains("Removed 1"));
}

#[test]
fn context_menu_targets_the_selection_or_just_the_clicked_photo() {
    // `app_with_photos` starts the app in Develop, so this already
    // exercises `context_menu_targets` the way the filmstrip's right-click
    // calls it (#322); `thumb_context_menu` is the one call site both the
    // Library grid and the Develop filmstrip share, so a single test on
    // the module-agnostic resolver here covers both menus.
    let (mut app, ids) = app_with_photos(3);
    assert_eq!(app.session.module(), Module::Develop);
    // Right-clicking a tile that's part of the selection targets all of it.
    app.session.select(vec![ids[0], ids[1]]);
    assert_eq!(app.context_menu_targets(ids[0]), vec![ids[0], ids[1]]);
    // Right-clicking a tile outside the selection targets only that tile
    // and leaves the existing selection untouched.
    assert_eq!(app.context_menu_targets(ids[2]), vec![ids[2]]);
    assert_eq!(app.session.selection(), &[ids[0], ids[1]]);
}

#[test]
fn right_click_delete_opens_the_shared_prompt_from_library_or_develop() {
    // #322: the filmstrip's right-click Delete needs the same guard the
    // Library grid's already relies on to work from Develop too, without
    // widening the separate File-menu / Delete-key entry point.
    let (mut app, ids) = app_with_photos(2);
    assert_eq!(app.session.module(), Module::Develop);
    app.open_delete_prompt();
    assert!(
        app.overlays.delete_prompt.is_none(),
        "selection-based File/key delete stays Library-only"
    );
    app.open_delete_prompt_for(vec![ids[0], ids[1]]);
    assert_eq!(
        app.overlays.delete_prompt.as_ref().map(|p| p.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "opens from Develop, targeting exactly the ids passed in"
    );

    // A second call while the prompt is already open is a no-op, so a
    // stray menu invocation can't spawn a second destructive prompt.
    app.open_delete_prompt_for(vec![ids[0]]);
    assert_eq!(
        app.overlays.delete_prompt.as_ref().map(|p| p.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "already-open guard leaves the first prompt untouched"
    );

    app.overlays.delete_prompt = None;
    app.session.enter_module(Module::Library);
    app.open_delete_prompt_for(vec![ids[0], ids[1]]);
    assert_eq!(
        app.overlays.delete_prompt.as_ref().map(|p| p.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "still opens from Library, the same confirmation the keybinding uses"
    );
}

/// #322: deleting the active photo from Develop must leave `active_id`
/// and the filmstrip's selection pointed at a surviving photo rather than
/// a dangling id — mirrors what Library-triggered delete already does
/// via the shared `fixup_selection_after_delete`.
#[test]
fn delete_from_develop_repoints_the_active_photo_to_a_survivor() {
    let (mut app, ids) = app_with_photos(3);
    assert_eq!(app.session.active_id(), Some(ids[0]));

    app.session.select(vec![ids[0]]);
    app.remove_from_catalog(&[ids[0]]);

    let active = app.session.active_id().expect("a survivor becomes active");
    assert!(active == ids[1] || active == ids[2]);
    assert!(app.asset(active).is_some());
    assert!(app.overlays.delete_prompt.is_none());
}

/// #322: deleting every photo from Develop must clear the active photo
/// rather than leave a dangling id — `develop_view` falls back to Library
/// when `active_id()` is `None`.
#[test]
fn delete_from_develop_clears_active_id_when_nothing_survives() {
    let (mut app, ids) = app_with_photos(1);
    app.session.select(vec![ids[0]]);
    app.remove_from_catalog(&[ids[0]]);

    assert_eq!(app.session.active_id(), None);
    assert!(app.session.selection().is_empty());
}

#[test]
fn copy_to_folder_suffixes_collisions_and_skips_unreachable() {
    use std::io::Write;
    let src_a = tempfile::tempdir().unwrap();
    let src_b = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();

    let write_img = |dir: &std::path::Path| {
        let p = dir.join("IMG.arw");
        std::fs::File::create(&p)
            .unwrap()
            .write_all(b"raw")
            .unwrap();
        p
    };
    // Two real files sharing a filename from different folders, plus one
    // asset on an unreachable path (fake_asset_n's /photos/*.arw never
    // exists — stands in for an unplugged external drive).
    let sources = [
        Some(write_img(src_a.path())),
        Some(write_img(src_b.path())),
        None,
    ];

    let cat = Catalog::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (i, src) in sources.into_iter().enumerate() {
        let mut a = fake_asset_n(i);
        if let Some(p) = src {
            a.path = p;
            a.filename = "IMG.arw".into();
        }
        ids.push(cat.insert_asset(&a).unwrap());
    }
    let mut app = RpeApp::new(cat);

    app.copy_assets_to_folder(&ids, dest.path());

    // Both real files land, the collision suffixed so neither overwrites.
    assert!(dest.path().join("IMG.arw").is_file());
    assert!(dest.path().join("IMG-1.arw").is_file());
    // The unreachable source is skipped, never dropped silently.
    assert!(
        app.status.contains("skipped 1"),
        "status was: {}",
        app.status
    );
}

#[test]
fn preview_wheel_navigation_uses_one_step_per_line_wheel_event() {
    assert_eq!(wheel_step_from_lines(-3.0), 1);
    assert_eq!(wheel_step_from_lines(3.0), -1);
    assert_eq!(wheel_step_from_lines(0.0), 0);
}

#[test]
fn point_wheel_steps_accumulate_until_a_photo_boundary() {
    let mut points = 60.0;
    assert_eq!(consume_point_wheel_steps(&mut points), 0);
    assert_eq!(points, 60.0);

    points += 60.0;
    assert_eq!(consume_point_wheel_steps(&mut points), 1);
    assert_eq!(points, 0.0);

    points = -240.0;
    assert_eq!(consume_point_wheel_steps(&mut points), -2);
    assert_eq!(points, 0.0);
}

#[test]
fn asset_preview_full_size_respects_orientation() {
    let (app, ids) = app_with_photos(1);
    let mut asset = app.asset(ids[0]).unwrap().clone();
    asset.metadata.width = 6000;
    asset.metadata.height = 4000;
    asset.metadata.orientation = rpe_core::Orientation::Rotate90;
    assert_eq!(asset_preview_full_size(&asset), egui::vec2(4000.0, 6000.0));
}
#[test]
fn navigation_walks_library_order_and_stops_at_the_ends() {
    let (mut app, ids) = app_with_photos(3);

    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(ids[1]));
    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(ids[2]));
    app.navigate(1); // last photo: stay put, don't wrap
    assert_eq!(app.session.active_id(), Some(ids[2]));

    app.navigate(-1);
    app.navigate(-1);
    assert_eq!(app.session.active_id(), Some(ids[0]));
    app.navigate(-1); // first photo: stay put
    assert_eq!(app.session.active_id(), Some(ids[0]));
}

#[test]
fn folder_filter_limits_visible_assets_and_navigation() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut bird0 = fake_asset_n(0);
    bird0.path = "/library/birds/0.arw".into();
    let id0 = cat.insert_asset(&bird0).unwrap();
    let mut mammal = fake_asset_n(1);
    mammal.path = "/library/mammals/1.arw".into();
    let id1 = cat.insert_asset(&mammal).unwrap();
    let mut bird2 = fake_asset_n(2);
    bird2.path = "/library/birds/2.arw".into();
    let id2 = cat.insert_asset(&bird2).unwrap();

    let mut app = RpeApp::new(cat);
    app.session.set_active(id1);
    app.session.enter_module(Module::Develop);
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/birds",
    ))));

    assert_eq!(app.visible_asset_ids(), vec![id0, id2]);
    assert_eq!(app.session.active_id(), Some(id0));
    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(id2));
    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(id2));
    app.navigate(-1);
    assert_eq!(app.session.active_id(), Some(id0));
}

#[test]
fn import_row_label_formats_datetime_folder_and_count() {
    let info = |source: Option<&str>| ImportInfo {
        id: 1,
        started_at: "2026-06-13T08:05:25+00:00".to_string(),
        source: source.map(str::to_string),
        asset_count: 3,
    };
    assert_eq!(
        import_row_label(&info(Some("/cards/2026-trip"))),
        "2026-06-13 08:05 — 2026-trip (3)"
    );
    // No source recorded: the "— <folder>" part is omitted entirely.
    assert_eq!(import_row_label(&info(None)), "2026-06-13 08:05 (3)");
    // A root path has no `file_name()`: fall back to the full string.
    assert_eq!(
        import_row_label(&info(Some("/"))),
        "2026-06-13 08:05 — / (3)"
    );
}

#[test]
fn import_filter_limits_visible_assets_to_one_import() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();
    let other = cat.begin_import(None).unwrap();

    let mut a = fake_asset_n(0);
    a.import_id = Some(tracked);
    let id0 = cat.insert_asset(&a).unwrap();
    let mut b = fake_asset_n(1);
    b.import_id = Some(other);
    cat.insert_asset(&b).unwrap();
    let mut c = fake_asset_n(2);
    c.import_id = Some(tracked);
    let id2 = cat.insert_asset(&c).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Known(tracked),
    )));
    assert_eq!(app.visible_asset_ids(), vec![id0, id2]);
}

#[test]
fn untracked_filter_shows_only_assets_with_no_import_event() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();

    let mut a = fake_asset_n(0);
    a.import_id = Some(tracked);
    cat.insert_asset(&a).unwrap();
    let untracked_asset = fake_asset_n(1); // import_id: None
    let id1 = cat.insert_asset(&untracked_asset).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Untracked,
    )));
    assert_eq!(app.visible_asset_ids(), vec![id1]);
}

#[test]
fn import_and_folder_filters_are_mutually_exclusive() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();
    let mut a = fake_asset_n(0);
    a.path = "/library/birds/0.arw".into();
    a.import_id = Some(tracked);
    let id0 = cat.insert_asset(&a).unwrap();
    let mut b = fake_asset_n(1);
    b.path = "/library/mammals/1.arw".into();
    let id1 = cat.insert_asset(&b).unwrap();

    let mut app = RpeApp::new(cat);

    // A folder filter, then an import filter: the import filter replaces
    // it outright — a single `library_filter` slot, not two independent
    // toggles.
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/mammals",
    ))));
    assert_eq!(app.visible_asset_ids(), vec![id1]);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Known(tracked),
    )));
    assert_eq!(app.visible_asset_ids(), vec![id0]);

    // And the reverse: an import filter replaced by a folder filter.
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/mammals",
    ))));
    assert_eq!(app.visible_asset_ids(), vec![id1]);

    // "All Photos" clears either.
    app.set_library_filter(None);
    assert_eq!(app.visible_asset_ids(), vec![id0, id1]);
}

#[test]
fn import_filter_selection_fixup_repoints_active_asset_outside_the_filter() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();
    let mut a = fake_asset_n(0);
    a.import_id = Some(tracked);
    let id0 = cat.insert_asset(&a).unwrap();
    let untracked_asset = fake_asset_n(1);
    let id1 = cat.insert_asset(&untracked_asset).unwrap();

    let mut app = RpeApp::new(cat);
    app.session.set_active(id1);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Known(tracked),
    )));
    // The active asset (id1) is outside the new filter, so selection
    // fixes up to the first visible asset — mirrors the folder-filter
    // fixup this generalizes.
    assert_eq!(app.session.active_id(), Some(id0));
}

#[test]
fn cull_filter_narrows_by_stars_flag_and_composes_with_the_sidebar() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut bird = fake_asset_n(0);
    bird.path = "/library/birds/0.arw".into();
    let bird = cat.insert_asset(&bird).unwrap();
    let mut mammal = fake_asset_n(1);
    mammal.path = "/library/mammals/1.arw".into();
    let mammal = cat.insert_asset(&mammal).unwrap();
    let mut bird2 = fake_asset_n(2);
    bird2.path = "/library/birds/2.arw".into();
    let bird2 = cat.insert_asset(&bird2).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_rating(bird, 2);
    app.set_rating(mammal, 4);
    app.set_flag(bird2, Flag::Reject);

    // A star click defaults to "at least N" (Lightroom's ≥).
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(2)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird, mammal]);

    // The = comparator keeps only that exact star count, ≤ the ceiling.
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Exactly(2)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird]);
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtMost(2)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird, bird2]);

    // Unrated is exactly zero stars, not "≥ 0" (which would match all).
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Unrated),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird2]);

    // The flag filter matches the exact state, Unflagged included.
    app.set_cull_filter(CullFilter {
        rating: None,
        flag: Some(Flag::Reject),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird2]);
    app.set_cull_filter(CullFilter {
        rating: None,
        flag: Some(Flag::Unflagged),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird, mammal]);

    // Stars AND flag AND the sidebar folder selection all compose.
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(1)),
        flag: Some(Flag::Unflagged),
        ..Default::default()
    });
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/birds",
    ))));
    assert_eq!(app.visible_asset_ids(), vec![bird]);
}

#[test]
fn rating_op_cycles_like_lightroom_and_maps_to_the_filter() {
    // Default and cycle order mirror Lightroom's comparator: ≥ → = → ≤.
    assert_eq!(RatingOp::default(), RatingOp::AtLeast);
    assert_eq!(RatingOp::AtLeast.cycle(), RatingOp::Exactly);
    assert_eq!(RatingOp::Exactly.cycle(), RatingOp::AtMost);
    assert_eq!(RatingOp::AtMost.cycle(), RatingOp::AtLeast);

    assert_eq!(RatingOp::AtLeast.apply(3), RatingFilter::AtLeast(3));
    assert_eq!(RatingOp::Exactly.apply(3), RatingFilter::Exactly(3));
    assert_eq!(RatingOp::AtMost.apply(3), RatingFilter::AtMost(3));

    assert_eq!(RatingOp::AtLeast.symbol(), "≥");
    assert_eq!(RatingOp::Exactly.symbol(), "=");
    assert_eq!(RatingOp::AtMost.symbol(), "≤");
}

#[test]
fn cull_filter_label_matches_exact() {
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Red);
    app.set_label(ids[1], ColorLabel::Blue);
    // ids[2] stays ColorLabel::None (unlabeled).

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::Red),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[0]]);

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::Blue),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[1]]);
}

#[test]
fn cull_filter_unlabeled_only() {
    // ColorLabel::None is a real, selectable filter value: "show only
    // unlabeled photos" (mirrors the existing "Unrated" rating chip).
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Red);
    app.set_label(ids[1], ColorLabel::Blue);

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::None),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[2]]);
}

#[test]
fn cull_filter_tag_matches_case_insensitively() {
    let (mut app, ids) = app_with_photos(2);
    app.session.catalog.add_tag(ids[0], "Portrait").unwrap();
    app.reload_assets();

    app.set_cull_filter(CullFilter {
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[0]]);
}

#[test]
fn canonical_tag_trims_and_reuses_existing_case_variant() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("Portrait");

    // A differently-cased, differently-spaced retype resolves to the
    // spelling already stored, not the newly typed casing.
    assert_eq!(
        app.canonical_tag("  portrait  "),
        Some("Portrait".to_string())
    );
    assert_eq!(app.canonical_tag("PORTRAIT"), Some("Portrait".to_string()));
    // A genuinely new tag keeps its typed spelling (first-seen case).
    assert_eq!(app.canonical_tag("Beach"), Some("Beach".to_string()));
    assert_eq!(app.canonical_tag("   "), None);
    assert_eq!(app.canonical_tag(""), None);
    let _ = ids;
}

#[test]
fn add_tag_persists_and_updates_memory() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");

    assert_eq!(
        app.session.catalog.tags_for(ids[0]).unwrap(),
        vec!["portrait".to_string()]
    );
    assert_eq!(app.asset(ids[0]).unwrap().cull.tags, vec!["portrait"]);
}

#[test]
fn remove_tag_persists_and_updates_memory() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");
    app.remove_tag_from_targets("portrait");

    assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
    assert!(app.asset(ids[0]).unwrap().cull.tags.is_empty());
}

#[test]
fn add_tag_reuses_existing_case_variant() {
    // The anti-dupe hazard: adding "portrait" after "Portrait" already
    // exists must not create a second `tags` row — the stored/in-memory
    // tag must stay "Portrait" with exactly one entry.
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("Portrait");
    app.session.set_active(ids[1]);
    app.add_tag_to_targets("PORTRAIT");

    assert_eq!(
        app.session.catalog.tags_for(ids[1]).unwrap(),
        vec!["Portrait".to_string()],
        "the existing spelling is reused, not the newly typed casing"
    );
    assert_eq!(app.asset(ids[1]).unwrap().cull.tags, vec!["Portrait"]);
    assert_eq!(
        app.distinct_tags(),
        vec!["Portrait".to_string()],
        "exactly one distinct tag across the catalog"
    );
}

#[test]
fn add_empty_tag_is_noop() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("   ");

    assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
    assert!(app.asset(ids[0]).unwrap().cull.tags.is_empty());
}

#[test]
fn add_tag_applies_to_whole_selection() {
    let (mut app, ids) = app_with_photos(3);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("beach");

    assert_eq!(
        app.session.catalog.tags_for(ids[0]).unwrap(),
        vec!["beach".to_string()]
    );
    assert_eq!(
        app.session.catalog.tags_for(ids[1]).unwrap(),
        vec!["beach".to_string()]
    );
    assert!(
        app.session.catalog.tags_for(ids[2]).unwrap().is_empty(),
        "photo outside the selection is untouched"
    );

    // With only the active photo selected, the tag applies to it alone.
    app.session.select_single(ids[2]);
    app.add_tag_to_targets("solo");
    assert_eq!(
        app.session.catalog.tags_for(ids[2]).unwrap(),
        vec!["solo".to_string()]
    );
    assert!(app.session.catalog.tags_for(ids[0]).unwrap().len() == 1);
}

#[test]
fn remove_tag_applies_to_whole_selection() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("beach");
    app.remove_tag_from_targets("beach");

    assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
    assert!(app.session.catalog.tags_for(ids[1]).unwrap().is_empty());
}

#[test]
fn assigned_tag_appears_in_group_and_filter_without_reload() {
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("portrait");

    // Group-by-tag sees the new tag immediately (no `reload_assets` call).
    app.set_group_by(Some(GroupBy::Tag));
    let sections = visible_sections(&app);
    assert!(
        sections
            .iter()
            .any(|(k, ids_in)| k == "portrait" && ids_in.contains(&ids[0])),
        "tag section should include the just-tagged photo"
    );
    app.set_group_by(None);

    // Filter-by-tag also sees it immediately.
    app.set_cull_filter(CullFilter {
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[0]]);
}

#[test]
fn tag_editor_renders_chips_and_removes_via_x_click() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[0]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    assert!(harness.query_by_label("portrait").is_some());

    harness.get_by_label("x").click();
    harness.run();

    assert!(harness.state().asset(ids[0]).unwrap().cull.tags.is_empty());
    assert!(harness.query_by_label("portrait").is_none());
}

#[test]
fn tag_editor_add_field_and_button_add_a_tag() {
    use egui_kittest::kittest::Queryable;
    let (app, ids) = app_with_photos(1);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[0]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("sunset");
    harness.run();
    harness.get_by_label("Add").click();
    harness.run();

    assert_eq!(
        harness.state().asset(ids[0]).unwrap().cull.tags,
        vec!["sunset".to_string()]
    );
    assert_eq!(
        harness.state().tag_input.peek(),
        "",
        "the add field clears after adding"
    );
}

#[test]
fn tag_editor_suggests_and_adds_from_distinct_tags() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("portrait");
    app.session.set_active(ids[1]);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[1]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("port");
    harness.run();

    // The suggestion for the catalog-wide "portrait" tag appears and can
    // be clicked directly, adding it without typing the rest.
    harness.get_by_label("portrait").click();
    harness.run();

    assert_eq!(
        harness.state().asset(ids[1]).unwrap().cull.tags,
        vec!["portrait".to_string()]
    );
}

#[test]
fn tag_editor_arrow_down_highlights_a_suggestion_and_enter_picks_it() {
    // `TextEdit` claims Up/Down itself for cursor movement, so reaching
    // the suggestion list by arrow key needs the editor's own highlight
    // index (Tab/Shift+Tab separately reach it via egui's normal focus
    // order, covered by `tag_editor_suggests_and_adds_from_distinct_tags`
    // clicking a suggestion directly).
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("beach");
    app.session.set_active(ids[1]);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[1]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("bea");
    harness.run();

    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(harness.state().tag_input.suggestion_index(), Some(0));

    harness.key_press(egui::Key::Enter);
    harness.run();

    assert_eq!(
        harness.state().asset(ids[1]).unwrap().cull.tags,
        vec!["beach".to_string()],
        "Enter should add the arrow-highlighted suggestion, not the raw typed text"
    );
    assert_eq!(harness.state().tag_input.peek(), "");
    assert_eq!(harness.state().tag_input.suggestion_index(), None);
}

#[test]
fn tag_editor_clears_unsubmitted_text_when_the_photo_changes() {
    // Typing a tag for photo A, then switching to photo B without
    // submitting, must not carry the typed text over to B - otherwise a
    // later Enter/Add would tag the wrong photo.
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let id = app.session.active_id().unwrap();
            app.tag_editor(ui, id);
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("sunset");
    harness.run();
    assert_eq!(harness.state().tag_input.peek(), "sunset");

    harness.state_mut().session.set_active(ids[1]);
    harness.run();

    assert_eq!(
        harness.state().tag_input.peek(),
        "",
        "switching photos must clear unsubmitted tag text"
    );
    assert!(
        harness.state().asset(ids[1]).unwrap().cull.tags.is_empty(),
        "the abandoned text must not have been applied to the new photo"
    );
}

#[test]
fn library_metadata_panel_hosts_the_tag_editor() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");
    app.session.enter_module(Module::Library);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
        app,
    );
    harness.set_size(egui::vec2(320.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("Tags").is_some());
    assert!(harness.query_by_label("portrait").is_some());
    let _ = ids;
}

#[test]
fn library_metadata_panel_shows_placeholder_with_no_active_photo() {
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.session.select(std::iter::empty());
    assert_eq!(app.session.active_id(), None);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
        app,
    );
    harness.set_size(egui::vec2(320.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("Tags").is_none());
    assert!(harness
        .query_by_label("Select a photo to view and edit its tags.")
        .is_some());
}

#[test]
fn library_metadata_panel_shows_placeholder_for_a_stale_active_id() {
    // active_id() can point at an id no longer present in `self.assets`
    // (e.g. a removed/culled photo whose selection wasn't repointed) -
    // the panel must fall back to the placeholder rather than rendering
    // a tag editor for a nonexistent asset.
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.session.set_active(ids[0]);
    app.assets.clear();

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
        app,
    );
    harness.set_size(egui::vec2(320.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("Tags").is_none());
    assert!(harness
        .query_by_label("Select a photo to view and edit its tags.")
        .is_some());
}

#[test]
fn library_view_reserves_no_metadata_panel_width_with_nothing_selected() {
    // The right panel must not permanently cost the grid width when
    // there's no photo to show metadata for.
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(3);
    app.session.select(std::iter::empty());
    assert_eq!(app.session.active_id(), None);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();

    assert!(
        harness
            .query_by_label("Select a photo to view and edit its tags.")
            .is_none(),
        "the metadata panel should not render at all with no selection"
    );
}

#[test]
fn rename_tag_wrapper_refreshes_memory() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("wip");
    app.session.select_single(ids[0]);

    app.rename_tag_globally("wip", "final").unwrap();

    assert_eq!(
        app.asset(ids[0]).unwrap().cull.tags,
        vec!["final".to_string()],
        "in-memory tags must reflect the rename without a reload"
    );
    assert_eq!(
        app.asset(ids[1]).unwrap().cull.tags,
        vec!["final".to_string()]
    );
    assert_eq!(app.distinct_tags(), vec!["final".to_string()]);

    // Group/filter-by-tag also see the new name immediately.
    app.set_cull_filter(CullFilter {
        tag: Some("final".to_string()),
        ..Default::default()
    });
    let mut visible = app.visible_asset_ids();
    visible.sort();
    let mut expected = vec![ids[0], ids[1]];
    expected.sort();
    assert_eq!(visible, expected);
}

#[test]
fn rename_tag_wrapper_into_existing_merges_in_memory() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("old");
    app.session.select_single(ids[1]);
    app.add_tag_to_targets("target");

    app.rename_tag_globally("old", "target").unwrap();

    assert_eq!(
        app.asset(ids[0]).unwrap().cull.tags,
        vec!["target".to_string()]
    );
    assert_eq!(app.distinct_tags(), vec!["target".to_string()]);
}

#[test]
fn delete_tag_wrapper_refreshes_memory() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("temp");
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("keep");

    app.delete_tag_globally("temp").unwrap();

    assert!(app
        .asset(ids[0])
        .unwrap()
        .cull
        .tags
        .contains(&"keep".to_string()));
    assert!(!app
        .asset(ids[0])
        .unwrap()
        .cull
        .tags
        .contains(&"temp".to_string()));
    assert!(app.asset(ids[1]).unwrap().cull.tags.is_empty());
    assert!(!app.distinct_tags().contains(&"temp".to_string()));
}

#[test]
fn manage_tags_overlay_lists_tags_with_counts() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("beach");
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("sunset");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("beach (2 photos)").is_some());
    assert!(harness.query_by_label("sunset (1 photo)").is_some());
}

#[test]
fn manage_tags_overlay_rename_merges_and_refreshes_list() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("old");
    app.session.select_single(ids[1]);
    app.add_tag_to_targets("target");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    // Rows are sorted by name ("old" < "target"), so the first Rename
    // button belongs to "old".
    let rename_buttons: Vec<_> = harness.get_all_by_label("Rename").collect();
    assert_eq!(rename_buttons.len(), 2);
    rename_buttons[0].click();
    harness.run();

    // The field starts pre-filled with "old" (the row's current name);
    // drive the edit through the actual widget rather than injecting
    // state, so this exercises the real Save-click commit path.
    harness
        .state_mut()
        .overlays
        .manage_tags
        .as_mut()
        .unwrap()
        .renaming
        .as_mut()
        .unwrap()
        .1
        .clear();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("target");
    harness.run();
    harness.get_by_label("Save").click();
    harness.run();

    assert_eq!(
        harness.state().asset(ids[0]).unwrap().cull.tags,
        vec!["target".to_string()],
        "rename-into-existing must merge, not error"
    );
    assert!(harness.query_by_label("old (1 photo)").is_none());
    assert!(harness.query_by_label("target (2 photos)").is_some());
}

#[test]
fn manage_tags_overlay_delete_requires_confirmation() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("temp");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    harness.get_by_label("Delete").click();
    harness.run();

    // Clicking Delete only opens the confirmation - the tag must still
    // be present until the confirm dialog's own Delete is clicked.
    assert!(
        harness
            .state()
            .asset(ids[0])
            .unwrap()
            .cull
            .tags
            .contains(&"temp".to_string()),
        "tag must survive the first click; only the confirm commits the delete"
    );
    assert!(harness
        .query_by_label("Delete the tag \"temp\" from every photo that has it?")
        .is_some());

    let delete_buttons: Vec<_> = harness.get_all_by_label("Delete").collect();
    assert_eq!(
        delete_buttons.len(),
        2,
        "row Delete + confirm dialog Delete"
    );
    delete_buttons[1].click();
    harness.run();

    assert!(harness.state().asset(ids[0]).unwrap().cull.tags.is_empty());
    assert!(harness.query_by_label("temp (1 photo)").is_none());
}

#[test]
fn manage_tags_overlay_escape_cancels_rename_without_closing_window() {
    // Esc while a row is mid-rename must cancel just that edit, not the
    // whole window - otherwise it's a surprising way to lose the dialog
    // when the user only meant to back out of the inline edit (the row's
    // own Cancel button implies that's the expected Esc scope).
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.add_tag_to_targets("wip");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    harness.get_by_label("Rename").click();
    harness.run();
    assert!(harness
        .state()
        .overlays
        .manage_tags
        .as_ref()
        .unwrap()
        .renaming
        .is_some());

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert!(
        harness.state().overlays.manage_tags.is_some(),
        "Esc must not close the whole window while a rename is in progress"
    );
    assert!(
        harness
            .state()
            .overlays
            .manage_tags
            .as_ref()
            .unwrap()
            .renaming
            .is_none(),
        "Esc must cancel the in-progress rename"
    );

    // A second Esc, with no rename in progress, does close the window.
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().overlays.manage_tags.is_none());
}

#[test]
fn focus_tag_field_key_press_focuses_the_add_field() {
    // End-to-end: pressing the default T binding must flow through
    // handle_keys (App-context dispatch) into tag_editor's
    // focus-request consumption, actually moving keyboard focus.
    use egui_kittest::kittest::Queryable;
    let (app, ids) = app_with_photos(1);

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
            app.tag_editor(ui, ids[0]);
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    assert!(
        !harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .is_focused(),
        "the field must start unfocused"
    );

    harness.key_press(egui::Key::T);
    harness.run();

    assert!(
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .is_focused(),
        "the default T binding must focus the tag add field"
    );
    assert!(
        !harness.state().tag_input.focus_requested(),
        "the one-shot flag must be consumed after focusing"
    );
}

#[test]
fn focus_tag_field_key_press_is_a_noop_when_no_tag_editor_will_render() {
    // If the focus request were armed unconditionally whenever T fires,
    // it would sit stale until some later frame's tag_editor finally
    // consumes it - stealing focus with no corresponding keypress, on
    // whatever photo happens to be active by then. Guard: Library with no
    // active photo (library_metadata_panel never calls tag_editor) must
    // not set the flag at all.
    let (mut app, _ids) = app_with_photos(1);
    app.session.enter_module(Module::Library);
    app.session.select(std::iter::empty());
    assert_eq!(app.session.active_id(), None);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness.key_press(egui::Key::T);
    harness.run();

    assert!(
        !harness.state().tag_input.focus_requested(),
        "no tag editor will render this frame, so the flag must not be set"
    );
}

#[test]
fn focus_tag_field_key_press_is_a_noop_in_develop_fullscreen() {
    // Same hazard as the Library case, but for Develop: the develop_panel
    // hosting tag_editor is skipped entirely while fullscreen, so T must
    // not arm a focus request that would otherwise fire later - possibly
    // on a different photo - after the user exits fullscreen or navigates.
    let (mut app, _ids) = app_with_photos(1);
    app.preview_state.filmstrip_mut().set_fullscreen(true);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness.key_press(egui::Key::T);
    harness.run();

    assert!(
        !harness.state().tag_input.focus_requested(),
        "the develop panel (and its tag_editor) is hidden in fullscreen, \
         so the flag must not be set"
    );
}

#[test]
fn cull_filter_label_and_tag_and_with_rating() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 4);
    app.set_label(ids[0], ColorLabel::Red);
    app.session.catalog.add_tag(ids[0], "portrait").unwrap();

    app.set_rating(ids[1], 4);
    app.set_label(ids[1], ColorLabel::Red);
    // ids[1] has no "portrait" tag, so it must drop out below.

    app.set_rating(ids[2], 4);
    app.session.catalog.add_tag(ids[2], "portrait").unwrap();
    // ids[2] has no Red label, so it must drop out below.
    app.reload_assets();

    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(4)),
        label: Some(ColorLabel::Red),
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert_eq!(
        app.visible_asset_ids(),
        vec![ids[0]],
        "only the photo matching rating AND label AND tag is visible"
    );
}

#[test]
fn cull_filter_is_active_includes_label_and_tag() {
    assert!(CullFilter {
        label: Some(ColorLabel::Red),
        ..Default::default()
    }
    .is_active());
    assert!(CullFilter {
        tag: Some("portrait".to_string()),
        ..Default::default()
    }
    .is_active());
    assert!(!CullFilter::default().is_active());
}

#[test]
fn clear_resets_label_and_tag() {
    let (mut app, ids) = app_with_photos(1);
    app.set_label(ids[0], ColorLabel::Red);
    app.session.catalog.add_tag(ids[0], "portrait").unwrap();
    app.reload_assets();

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::Red),
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert!(app.browse.cull_filter().is_active());

    app.set_cull_filter(CullFilter::default());
    assert_eq!(*app.browse.cull_filter(), CullFilter::default());
}

#[test]
fn cull_filter_repoints_selection_and_clears_it_when_nothing_matches() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[2], 5);
    app.session.set_active(ids[0]);

    // The active photo drops out of the filter: selection re-anchors to
    // the first visible one, same as a sidebar folder/import switch.
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(5)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.session.active_id(), Some(ids[2]));

    // Nothing matches: the selection clears rather than pointing at a
    // hidden photo.
    app.set_cull_filter(CullFilter {
        rating: None,
        flag: Some(Flag::Pick),
        ..Default::default()
    });
    assert!(app.visible_asset_ids().is_empty());
    assert!(app.session.selection().is_empty());
}

#[test]
fn filter_bar_stars_flags_and_clear_drive_the_cull_filter() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[1], 3);
    app.set_flag(ids[2], Flag::Pick);
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.filter_bar(ui), app);
    harness.set_size(egui::vec2(1100.0, 60.0));
    harness.run();

    // Click the third star: "3 stars or more" (the default ≥ comparator).
    harness.get_all_by_label("★").nth(2).unwrap().click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().rating,
        Some(RatingFilter::AtLeast(3))
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);

    // The comparator toggle re-reads the active stars: ≥3 → =3 → ≤3.
    harness.get_by_label("≥").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().rating,
        Some(RatingFilter::Exactly(3))
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);
    harness.get_by_label("=").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().rating,
        Some(RatingFilter::AtMost(3))
    );
    assert_eq!(harness.state().visible_asset_ids().len(), 3);

    // Clicking the active star again toggles the rating filter off; the
    // comparator choice itself sticks around for the next click.
    harness.get_all_by_label("★").nth(2).unwrap().click();
    harness.run();
    assert_eq!(*harness.state().browse.cull_filter(), CullFilter::default());
    assert_eq!(harness.state().browse.rating_op(), RatingOp::AtMost);

    // "Picked" narrows to the flagged photo; "Clear" resets the bar.
    harness.get_by_label("Picked").click();
    harness.run();
    assert_eq!(harness.state().browse.cull_filter().flag, Some(Flag::Pick));
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[2]]);
    harness.get_by_label("Clear").click();
    harness.run();
    assert!(!harness.state().browse.cull_filter().is_active());
    assert_eq!(harness.state().visible_asset_ids().len(), 3);
}

#[test]
fn filter_bar_label_chip_and_tag_combo_drive_the_cull_filter() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Red);
    app.session.catalog.add_tag(ids[1], "portrait").unwrap();
    app.reload_assets();

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.filter_bar(ui), app);
    harness.set_size(egui::vec2(900.0, 60.0));
    harness.run();

    // Clicking the "Red" label chip narrows to the labeled photo.
    harness.get_by_label("Red").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().label,
        Some(ColorLabel::Red)
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[0]]);

    // Clicking the active chip again clears it (toggle semantics).
    harness.get_by_label("Red").click();
    harness.run();
    assert_eq!(harness.state().browse.cull_filter().label, None);
    assert_eq!(harness.state().visible_asset_ids().len(), 3);

    // The tag combo offers only tags that exist in the catalog; picking
    // one narrows to the tagged photo.
    harness.get_by_role(egui::accesskit::Role::ComboBox).click();
    harness.run();
    harness.get_by_label("portrait").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().tag.as_deref(),
        Some("portrait")
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);
}

#[test]
fn sort_default_is_capture_time_ascending() {
    // Deliberately insert out of capture-time order; the default sort
    // (CaptureTime/Asc) must reproduce Catalog::all_assets()' order (#8
    // decision 1), so the default Library view is unchanged.
    let rows: &[(&str, &str)] = &[
        ("zebra.arw", "2026-06-13T09:00:00"),
        ("alpha.arw", "2026-06-13T07:00:00"),
        ("mike.arw", "2026-06-13T08:00:00"),
    ];
    let cat = Catalog::open_in_memory().unwrap();
    for (name, cap) in rows {
        let mut a = fake_asset();
        a.path = format!("/photos/{name}").into();
        a.filename = (*name).to_string();
        a.content_hash = format!("hash-{name}");
        a.captured_at = Some((*cap).to_string());
        a.metadata.captured_at = a.captured_at.clone();
        cat.insert_asset(&a).unwrap();
    }
    let canonical: Vec<AssetId> = cat.all_assets().unwrap().iter().map(|a| a.id).collect();

    let app = RpeApp::new(cat);
    assert_eq!(app.browse.sort().0, SortKey::CaptureTime);
    assert_eq!(app.browse.sort().1, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), canonical);
}

#[test]
fn sort_by_rating_desc_orders_grid() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 2);
    app.set_rating(ids[1], 5);
    app.set_rating(ids[2], 3);

    app.set_sort(SortKey::Rating, SortOrder::Desc);
    assert_eq!(app.visible_asset_ids(), vec![ids[1], ids[2], ids[0]]);

    app.set_sort(SortKey::Rating, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), vec![ids[0], ids[2], ids[1]]);
}

#[test]
fn sort_by_filename_asc_is_alphabetical() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut names = ["charlie.arw", "alpha.arw", "bravo.arw"]
        .into_iter()
        .map(|name| {
            let mut a = fake_asset();
            a.path = format!("/photos/{name}").into();
            a.filename = name.to_string();
            a.content_hash = format!("hash-{name}");
            (name, cat.insert_asset(&a).unwrap())
        })
        .collect::<Vec<_>>();
    names.sort_by_key(|(name, _)| *name);
    let expected: Vec<AssetId> = names.into_iter().map(|(_, id)| id).collect();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Filename, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), expected);
}

#[test]
fn thumb_border_matches_label_color_and_skips_none() {
    assert_eq!(thumb_border(ColorLabel::None), None);
    for label in [
        ColorLabel::Red,
        ColorLabel::Yellow,
        ColorLabel::Green,
        ColorLabel::Blue,
        ColorLabel::Purple,
    ] {
        let stroke = thumb_border(label).expect("labeled thumbnail must have a border");
        assert_eq!(stroke.color, label_color(label));
    }
}

#[test]
fn thumb_tint_dims_only_rejects() {
    assert_eq!(
        thumb_tint(Flag::Reject),
        Some(egui::Color32::from_gray(100))
    );
    assert_eq!(thumb_tint(Flag::Pick), None);
    assert_eq!(thumb_tint(Flag::Unflagged), None);
}

#[test]
fn color_rename_strings() {
    assert_eq!(group_by_label(Some(GroupBy::Label)), "Color");
}

#[test]
fn filmstrip_shows_star_rating() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.set_rating(ids[0], 3);
    app.set_rating(ids[1], 0);

    let harness = filmstrip_harness(app);
    assert!(
        harness.query_by_label(&stars(3)).is_some(),
        "the rated photo's star count must always be visible in the filmstrip"
    );
    assert!(
        harness.query_by_label(&stars(0)).is_some(),
        "an unrated photo still shows its (empty) star row"
    );
}

#[test]
fn filmstrip_shows_flag_indicator() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.set_flag(ids[0], Flag::Pick);
    app.set_flag(ids[1], Flag::Reject);

    let harness = filmstrip_harness(app);
    assert!(
        harness.query_by_label(flag_glyph(Flag::Pick)).is_some(),
        "a picked photo's flag glyph must be visible in the filmstrip"
    );
    assert!(
        harness.query_by_label(flag_glyph(Flag::Reject)).is_some(),
        "a rejected photo's flag glyph must be visible in the filmstrip"
    );
}

/// A photo with more than one Develop version shows a compact `×N` count
/// in the filmstrip; a single-version photo shows nothing extra (#276).
/// The filmstrip must stay exactly one item per photo regardless.
#[test]
fn filmstrip_shows_version_count_indicator() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.create_version();
    app.reload_assets();

    let harness = filmstrip_harness(app);
    assert!(
        harness.query_by_label("×2").is_some(),
        "the two-version photo shows a ×2 indicator in the filmstrip"
    );
    assert!(
        harness.query_by_label("×1").is_none(),
        "a single-version photo shows no version-count indicator at all"
    );
}

#[test]
fn sort_grid_filmstrip_and_select_all_order_agree() {
    // Capture-time order deliberately disagrees with rating order, so a
    // materializer that forgets to sort (or sorts inconsistently) shows
    // up as a mismatch between the grid, filmstrip, and select-all order.
    let rows: &[(&str, &str, u8)] = &[
        ("zebra.arw", "2026-06-13T07:00:00", 1),
        ("alpha.arw", "2026-06-13T08:00:00", 5),
        ("mike.arw", "2026-06-13T09:00:00", 3),
    ];
    let cat = Catalog::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (name, cap, rating) in rows {
        let mut a = fake_asset();
        a.path = format!("/photos/{name}").into();
        a.filename = (*name).to_string();
        a.content_hash = format!("hash-{name}");
        a.captured_at = Some((*cap).to_string());
        a.metadata.captured_at = a.captured_at.clone();
        let id = cat.insert_asset(&a).unwrap();
        cat.set_rating(id, *rating).unwrap();
        ids.push(id);
    }

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.session.enter_module(Module::Develop);
    app.set_sort(SortKey::Rating, SortOrder::Desc);

    let grid_order = app.visible_asset_ids();
    let items_order: Vec<AssetId> = visible_items(&app).into_iter().map(|(id, _)| id).collect();

    let mut harness = filmstrip_harness(app);
    harness.run();
    let filmstrip_order: Vec<AssetId> = harness
        .state()
        .visible_assets_ordered()
        .into_iter()
        .map(|a| a.id)
        .collect();

    assert_eq!(grid_order, items_order, "grid ids vs grid items disagree");
    assert_eq!(
        grid_order, filmstrip_order,
        "grid and filmstrip order disagree"
    );
    assert_ne!(
        grid_order, ids,
        "sanity: rating order must differ from capture-time insertion order"
    );
}

#[test]
fn selection_order_agrees_with_grid_sections_when_grouped() {
    // The grid, the Develop filmstrip, and Action::SelectAll must all
    // resolve shift-click/select-all against the same flat order (#8). A
    // regression here (e.g. one call site reading the flat sort order
    // while another reads the grouped/deduped order) would silently
    // desync range-select between views whenever grouping reorders assets
    // relative to the flat sort.
    // Filename-ascending interleaves the two ratings (alpha, bravo,
    // charlie, delta); rating-grouped order pulls the two 2-stars
    // (bravo, delta) together ahead of the two 5-stars (alpha, charlie),
    // so grouping genuinely reshuffles relative to the flat sort.
    let rows: &[(&str, u8)] = &[
        ("alpha.arw", 5),
        ("bravo.arw", 2),
        ("charlie.arw", 5),
        ("delta.arw", 2),
    ];
    let cat = Catalog::open_in_memory().unwrap();
    let mut by_name = std::collections::HashMap::new();
    for (name, rating) in rows {
        let mut a = fake_asset();
        a.path = format!("/photos/{name}").into();
        a.filename = (*name).to_string();
        a.content_hash = format!("hash-{name}");
        let id = cat.insert_asset(&a).unwrap();
        cat.set_rating(id, *rating).unwrap();
        by_name.insert(*name, id);
    }

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.set_sort(SortKey::Filename, SortOrder::Asc);
    app.set_group_by(Some(GroupBy::Rating));

    let sections = visible_sections(&app);
    let expected_order = dedup_section_order(&sections);
    // Sanity: grouping really did reorder relative to the flat sort.
    assert_ne!(expected_order, app.visible_asset_ids());
    assert_eq!(
        app.selection_order(),
        expected_order,
        "selection_order must match the grid's grouped/deduped section order"
    );

    // A shift-click range from bravo to alpha (spanning the rating
    // section boundary) — exercised via `Session::select_range`, the same
    // logic `on_thumb_click`'s shift-click branch calls in both the grid
    // and the filmstrip — must select the grouped-order slice, not the
    // flat filename-order slice.
    let order = app.selection_order();
    app.session.select_single(by_name["bravo.arw"]);
    app.session.select_range(&order, by_name["alpha.arw"]);

    let bravo_pos = order
        .iter()
        .position(|id| *id == by_name["bravo.arw"])
        .unwrap();
    let alpha_pos = order
        .iter()
        .position(|id| *id == by_name["alpha.arw"])
        .unwrap();
    let (lo, hi) = if bravo_pos <= alpha_pos {
        (bravo_pos, alpha_pos)
    } else {
        (alpha_pos, bravo_pos)
    };
    assert_eq!(app.session.selection(), &order[lo..=hi]);
}

#[test]
fn sort_tie_break_is_stable_filename() {
    // Two assets tie on rating; the engine's filename tie-break must
    // decide the order deterministically, not insertion order.
    let cat = Catalog::open_in_memory().unwrap();
    let mut zebra = fake_asset();
    zebra.path = "/photos/zebra.arw".into();
    zebra.filename = "zebra.arw".into();
    zebra.content_hash = "hash-zebra".into();
    let zebra_id = cat.insert_asset(&zebra).unwrap();
    cat.set_rating(zebra_id, 3).unwrap();

    let mut alpha = fake_asset();
    alpha.path = "/photos/alpha.arw".into();
    alpha.filename = "alpha.arw".into();
    alpha.content_hash = "hash-alpha".into();
    let alpha_id = cat.insert_asset(&alpha).unwrap();
    cat.set_rating(alpha_id, 3).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Rating, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), vec![alpha_id, zebra_id]);

    app.set_sort(SortKey::Rating, SortOrder::Desc);
    assert_eq!(app.visible_asset_ids(), vec![zebra_id, alpha_id]);
}

#[test]
fn sort_bar_combo_and_direction_toggle_update_state() {
    use egui_kittest::kittest::{By, Queryable};
    let (app, _ids) = app_with_photos(3);
    assert_eq!(app.browse.sort().0, SortKey::CaptureTime);
    assert_eq!(app.browse.sort().1, SortOrder::Asc);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.sort_bar(ui), app);
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    // Direction toggle flips Asc -> Desc.
    harness.get_by_label("⏫").click();
    harness.run();
    assert_eq!(harness.state().browse.sort().1, SortOrder::Desc);

    // Opening the combo (identified by its currently selected value, since
    // it has no separate accessible label) and picking a key updates
    // sort_key.
    harness
        .get(
            By::new()
                .role(egui::accesskit::Role::ComboBox)
                .value("Capture time"),
        )
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Rating")
        .click();
    harness.run();
    assert_eq!(harness.state().browse.sort().0, SortKey::Rating);
}

#[test]
fn group_none_renders_flat_order() {
    // `group_by == None` must produce exactly one section whose id order
    // equals `visible_asset_ids()` — the pre-grouping flat grid (#8).
    let (app, ids) = app_with_photos(3);
    assert_eq!(app.browse.grouping().0, None);
    let sections = visible_sections(&app);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].1, app.visible_asset_ids());
    assert_eq!(sections[0].1, ids);
}

#[test]
fn group_by_rating_sections_in_key_order() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 2);
    app.set_rating(ids[1], 5);
    app.set_rating(ids[2], 2);

    app.set_group_by(Some(GroupBy::Rating));
    let sections = visible_sections(&app);

    // Keys are "N star" strings in BTreeMap (lexical) order, matching
    // `rpe_catalog::group` (#8) — single digits sort correctly lexically.
    let keys: Vec<&str> = sections.iter().map(|(k, _)| k.as_str()).collect();
    let mut sorted_keys = keys.clone();
    sorted_keys.sort();
    assert_eq!(keys, sorted_keys, "sections must be in key-sorted order");

    let two_star = sections
        .iter()
        .find(|(k, _)| k == "2 star")
        .expect("2 star section");
    assert_eq!(two_star.1, vec![ids[0], ids[2]]);
    let five_star = sections
        .iter()
        .find(|(k, _)| k == "5 star")
        .expect("5 star section");
    assert_eq!(five_star.1, vec![ids[1]]);
}

#[test]
fn group_within_section_respects_active_sort() {
    // Rating-group two photos that tie on rating but differ in filename;
    // sort by filename descending and confirm the section preserves that
    // order rather than insertion order (#8, decision 3: group over the
    // already-sorted visible list, no per-section re-sort).
    let cat = Catalog::open_in_memory().unwrap();
    let mut zebra = fake_asset();
    zebra.path = "/photos/zebra.arw".into();
    zebra.filename = "zebra.arw".into();
    zebra.content_hash = "hash-zebra".into();
    let zebra_id = cat.insert_asset(&zebra).unwrap();
    cat.set_rating(zebra_id, 3).unwrap();

    let mut alpha = fake_asset();
    alpha.path = "/photos/alpha.arw".into();
    alpha.filename = "alpha.arw".into();
    alpha.content_hash = "hash-alpha".into();
    let alpha_id = cat.insert_asset(&alpha).unwrap();
    cat.set_rating(alpha_id, 3).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Filename, SortOrder::Desc);
    app.set_group_by(Some(GroupBy::Rating));

    let sections = visible_sections(&app);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].1, vec![zebra_id, alpha_id]);
}

#[test]
fn group_keys_match_engine() {
    // Guards GUI/engine keying drift (#8, decision 2): for every asset and
    // dimension, `visible_sections`'s bucket membership must agree with
    // `GroupBy::keys_for`, the same function `rpe_catalog::group` uses.
    let cat = Catalog::open_in_memory().unwrap();
    let mut a = fake_asset_n(0);
    a.filename = "a.arw".into();
    let a_id = cat.insert_asset(&a).unwrap();
    cat.set_rating(a_id, 4).unwrap();
    cat.add_tag(a_id, "birds").unwrap();
    cat.add_tag(a_id, "wildlife").unwrap();

    let mut b = fake_asset_n(1);
    b.filename = "b.arw".into();
    let b_id = cat.insert_asset(&b).unwrap();

    let mut app = RpeApp::new(cat);
    app.reload_assets();

    for by in GroupBy::ALL {
        app.set_group_by(Some(by));
        let sections = visible_sections(&app);
        for (id, asset) in [
            (a_id, app.asset(a_id).unwrap().clone()),
            (b_id, app.asset(b_id).unwrap().clone()),
        ] {
            let expected_keys = by.keys_for(&asset);
            for k in &expected_keys {
                let (_, ids) = sections
                    .iter()
                    .find(|(key, _)| key == k)
                    .unwrap_or_else(|| panic!("missing section {k:?} for {by:?}"));
                assert!(ids.contains(&id), "section {k:?} missing asset {id}");
            }
        }
    }
}

#[test]
fn group_by_tag_multitag_asset_in_multiple_sections() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut a = fake_asset_n(0);
    a.filename = "a.arw".into();
    let id = cat.insert_asset(&a).unwrap();
    cat.add_tag(id, "birds").unwrap();
    cat.add_tag(id, "wildlife").unwrap();

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.set_group_by(Some(GroupBy::Tag));

    let sections = visible_sections(&app);
    let membership = sections.iter().filter(|(_, ids)| ids.contains(&id)).count();
    assert_eq!(membership, 2, "multi-tag asset must join both tag sections");
}

#[test]
fn group_tag_selection_order_dedupes_first_occurrence() {
    // The flat `order` passed to `on_thumb_click`/`select_range` must
    // dedupe an id that appears in multiple Tag sections, keeping its
    // first occurrence's position — otherwise shift-range math double
    // counts it (#8, decision 6, the load-bearing hazard).
    let cat = Catalog::open_in_memory().unwrap();
    let mut multi = fake_asset_n(0);
    multi.filename = "a.arw".into();
    let multi_id = cat.insert_asset(&multi).unwrap();
    cat.add_tag(multi_id, "birds").unwrap();
    cat.add_tag(multi_id, "wildlife").unwrap();

    let mut single = fake_asset_n(1);
    single.filename = "b.arw".into();
    let single_id = cat.insert_asset(&single).unwrap();
    cat.add_tag(single_id, "birds").unwrap();

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.set_group_by(Some(GroupBy::Tag));

    let sections = visible_sections(&app);
    // Reproduce library_view's flat-order construction.
    let mut order: Vec<AssetId> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, ids) in &sections {
        for id in ids {
            if seen.insert(*id) {
                order.push(*id);
            }
        }
    }

    let occurrences = order.iter().filter(|id| **id == multi_id).count();
    assert_eq!(occurrences, 1, "deduped order must list each id once");
    assert!(order.contains(&single_id));
}

#[test]
fn group_partitions_filtered_set_only() {
    // Grouping must partition the already-filtered visible list, never the
    // full catalog (#8, decision 8).
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 5);
    app.set_rating(ids[1], 2);
    app.set_rating(ids[2], 5);

    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(5)),
        ..Default::default()
    });
    app.set_group_by(Some(GroupBy::Rating));

    let sections = visible_sections(&app);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].0, "5 star");
    let all_ids: Vec<AssetId> = sections.iter().flat_map(|(_, ids)| ids.clone()).collect();
    assert!(
        !all_ids.contains(&ids[1]),
        "filtered-out asset must not appear"
    );
}

#[test]
fn group_bar_combo_updates_state() {
    use egui_kittest::kittest::{By, Queryable};
    let (app, _ids) = app_with_photos(3);
    assert_eq!(app.browse.grouping().0, None);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.group_bar(ui), app);
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    harness
        .get(
            By::new()
                .role(egui::accesskit::Role::ComboBox)
                .value("None"),
        )
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Date")
        .click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().0, Some(GroupBy::Date));

    harness
        .get(
            By::new()
                .role(egui::accesskit::Role::ComboBox)
                .value("Date"),
        )
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "None")
        .click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().0, None);
}

#[test]
fn collapsed_group_hides_thumbnails_but_keeps_selection_order() {
    // Decision 4 (#8 follow-up): collapsing a section is view-only. The
    // flat `selection_order()` that shift-range/arrow-nav resolve
    // positions against must still include the collapsed section's ids
    // in their normal position, even though `library_view` skips
    // rendering that section's thumbnails.
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 5);
    app.set_rating(ids[1], 2);
    app.set_rating(ids[2], 5);
    app.set_group_by(Some(GroupBy::Rating));

    let before = app.selection_order();
    app.browse.toggle_collapsed("5 star");
    let after = app.selection_order();

    assert_eq!(
        before, after,
        "collapsing a section must not change selection order"
    );
    assert!(after.contains(&ids[0]));
    assert!(after.contains(&ids[2]));

    // The rendering hazard: `library_view` checks
    // `collapsed_groups.contains(key)` per section before drawing its
    // thumbnails, so the collapsed "5 star" section's ids are absent from
    // what actually gets rendered even though they remain in
    // `selection_order()`.
    let sections = visible_sections(&app);
    let rendered: Vec<AssetId> = sections
        .iter()
        .filter(|(key, _)| !app.browse.is_collapsed(key))
        .flat_map(|(_, ids)| ids.clone())
        .collect();
    assert!(!rendered.contains(&ids[0]));
    assert!(!rendered.contains(&ids[2]));
    assert!(rendered.contains(&ids[1]));
}

#[test]
fn switching_group_by_clears_collapsed_state() {
    // `collapsed_groups` is keyed by the bare display-key string, which
    // isn't namespaced by dimension — e.g. a Tag named "reject" would
    // collide with Flag's "reject" section. Switching dimensions clears
    // collapse state so a section can't render pre-collapsed under a
    // dimension the user never touched.
    let (mut app, ids) = app_with_photos(2);
    app.set_flag(ids[0], Flag::Reject);
    app.set_group_by(Some(GroupBy::Flag));
    app.browse.toggle_collapsed("reject");
    assert!(app.browse.is_collapsed("reject"));

    app.set_group_by(Some(GroupBy::Tag));
    assert!(
        !app.browse.is_collapsed("reject"),
        "collapse state must not survive a group-by dimension switch"
    );
}

#[test]
fn toggle_collapse_via_header() {
    use egui_kittest::kittest::{By, Queryable};
    let (mut app, ids) = app_with_photos(2);
    app.set_rating(ids[0], 3);
    app.set_rating(ids[1], 3);
    app.set_group_by(Some(GroupBy::Rating));
    assert!(!app.browse.is_collapsed("3 star"));

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let caret = if app.browse.is_collapsed("3 star") {
                "▶"
            } else {
                "▼"
            };
            if ui
                .add(egui::Label::new(format!("{caret} 3 star (2)")).sense(egui::Sense::click()))
                .clicked()
            {
                app.browse.toggle_collapsed("3 star");
            }
        },
        app,
    );
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    harness.get(By::new().label("▼ 3 star (2)")).click();
    harness.run();
    assert!(harness.state().browse.is_collapsed("3 star"));

    harness.get(By::new().label("▶ 3 star (2)")).click();
    harness.run();
    assert!(!harness.state().browse.is_collapsed("3 star"));
}

#[test]
fn group_order_flip_reverses_sections() {
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Blue);
    app.set_label(ids[1], ColorLabel::Red);
    app.set_label(ids[2], ColorLabel::Green);
    app.set_group_by(Some(GroupBy::Label));

    assert_eq!(app.browse.grouping().1, SortOrder::Asc);
    let asc_keys: Vec<String> = visible_sections(&app).into_iter().map(|(k, _)| k).collect();

    app.set_group_order(SortOrder::Desc);
    let desc_keys: Vec<String> = visible_sections(&app).into_iter().map(|(k, _)| k).collect();

    let mut reversed = desc_keys.clone();
    reversed.reverse();
    assert_eq!(asc_keys, reversed);
    assert_ne!(asc_keys, desc_keys, "labels aren't a palindrome order");
}

#[test]
fn group_order_flip_does_not_change_within_section_order() {
    // Decision 5 (#8 follow-up): the group-order flip reorders which
    // section heads the list, but must not touch photo order within any
    // one section — that's `sort_order`'s job, not `group_order`'s.
    let cat = Catalog::open_in_memory().unwrap();
    let mut zebra = fake_asset_n(0);
    zebra.path = "/photos/zebra.arw".into();
    zebra.filename = "zebra.arw".into();
    zebra.content_hash = "hash-zebra".into();
    let zebra_id = cat.insert_asset(&zebra).unwrap();
    cat.set_rating(zebra_id, 3).unwrap();

    let mut alpha = fake_asset_n(1);
    alpha.path = "/photos/alpha.arw".into();
    alpha.filename = "alpha.arw".into();
    alpha.content_hash = "hash-alpha".into();
    let alpha_id = cat.insert_asset(&alpha).unwrap();
    cat.set_rating(alpha_id, 3).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Filename, SortOrder::Desc);
    app.set_group_by(Some(GroupBy::Rating));

    let asc_section = visible_sections(&app)
        .into_iter()
        .find(|(k, _)| k == "3 star")
        .unwrap();
    app.set_group_order(SortOrder::Desc);
    let desc_section = visible_sections(&app)
        .into_iter()
        .find(|(k, _)| k == "3 star")
        .unwrap();

    assert_eq!(asc_section.1, vec![zebra_id, alpha_id]);
    assert_eq!(
        asc_section.1, desc_section.1,
        "within-section order must be identical regardless of group_order"
    );
}

#[test]
fn group_flip_toggle_updates_state() {
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(2);
    app.set_group_by(Some(GroupBy::Date));
    assert_eq!(app.browse.grouping().1, SortOrder::Asc);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.group_bar(ui), app);
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    harness.get_by_label("⏫").click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().1, SortOrder::Desc);

    harness.get_by_label("⏬").click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().1, SortOrder::Asc);
}

#[test]
fn relink_report_reloads_repaired_paths_and_status() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut asset = fake_asset_n(0);
    asset.path = "/missing/a.arw".into();
    asset.filename = "a.arw".into();
    let id = cat.insert_asset(&asset).unwrap();
    cat.set_missing(id, true).unwrap();

    let mut app = RpeApp::new(cat);
    let repaired = PathBuf::from("/recovered/a.arw");
    app.session.catalog.relink_path(id, &repaired).unwrap();
    app.apply_relink_report(RelinkReport {
        relinked: vec![(id, repaired.clone())],
        still_missing: Vec::new(),
        not_searched: 0,
        candidates_hashed: 1,
    });

    let asset = app.asset(id).unwrap();
    assert_eq!(asset.path, repaired);
    assert!(!asset.missing);
    assert!(app.status.contains("relinked 1"));
    assert!(app.status.contains("0 still missing"));
}

#[test]
fn relink_report_preserves_folder_filter_after_reload() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut bird = fake_asset_n(0);
    bird.path = "/library/birds/a.arw".into();
    let bird_id = cat.insert_asset(&bird).unwrap();
    cat.set_missing(bird_id, true).unwrap();
    let mut mammal = fake_asset_n(1);
    mammal.path = "/library/mammals/b.arw".into();
    let mammal_id = cat.insert_asset(&mammal).unwrap();

    let mut app = RpeApp::new(cat);
    app.session.set_active(mammal_id);
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/birds",
    ))));
    assert_eq!(app.session.active_id(), Some(bird_id));

    let repaired = PathBuf::from("/library/birds/recovered-a.arw");
    app.session.catalog.relink_path(bird_id, &repaired).unwrap();
    app.apply_relink_report(RelinkReport {
        relinked: vec![(bird_id, repaired)],
        still_missing: Vec::new(),
        not_searched: 0,
        candidates_hashed: 1,
    });

    assert_eq!(app.visible_asset_ids(), vec![bird_id]);
    assert_eq!(app.session.active_id(), Some(bird_id));
    assert!(!app.asset(bird_id).unwrap().missing);
}

#[test]
fn navigation_swaps_the_edit_buffer_and_resets_history() {
    let (mut app, ids) = app_with_photos(2);

    // Edit photo 0 (a settled slider drag) and enter crop mode.
    app.develop.working_mut().exposure = 1.25;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    app.enter_crop_mode();

    // Step to photo 1: fresh buffer, fresh history, crop mode dropped.
    app.navigate(1);
    app.sync_working();
    assert_eq!(app.develop.working_id, Some(ids[1]));
    assert_eq!(app.develop.working().exposure, 0.0);
    assert!(app.develop.history.undo.is_empty());
    assert!(app.crop_edit().is_none());

    // ...and back: photo 0's persisted edit comes back with it.
    app.navigate(-1);
    app.sync_working();
    assert_eq!(app.develop.working().exposure, 1.25);
}

fn library_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    app.session.enter_module(Module::Library);
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();
    harness
}

#[test]
fn library_grid_loads_only_visible_uncached_thumbnails() {
    let (app, ids) = app_with_photos(20);
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
        },
        {
            let mut app = app;
            app.session.enter_module(Module::Library);
            app
        },
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.step();

    let attempted = ids
        .iter()
        .filter(|id| {
            let path = &harness.state().asset(**id).unwrap().path;
            harness.state().images.thumb_cached(**id, path)
        })
        .count();
    assert!(
        attempted > 0,
        "the visible grid should start loading thumbnails"
    );
    assert!(
        attempted < ids.len(),
        "off-screen thumbnails should remain lazy: attempted={attempted} total={}",
        ids.len()
    );
}

fn secondary_click(harness: &mut egui_kittest::Harness<'static, RpeApp>, pos: egui::Pos2) {
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
    }
    harness.run();
}

#[test]
fn grid_single_click_selects_and_double_click_opens_develop() {
    use egui::Modifiers;
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(3);
    app.session.enter_module(Module::Library);
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
        },
        app,
    );
    // Wider than the other Library harnesses: this test locates cells by
    // position (`nth`), so the grid needs enough width past the folder
    // and tag-metadata side panels to keep 3 cells on one row.
    harness.set_size(egui::vec2(1400.0, 720.0));
    harness.run();

    // A single click on the second cell (fake paths have no preview, so
    // cells render as "(no preview)" buttons) selects it — and stays in
    // the Library, the point of #191.
    harness
        .get_all_by_label("(no preview)")
        .nth(1)
        .unwrap()
        .click();
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[1]));
    assert_eq!(harness.state().session.module(), Module::Library);

    // A double-click selects and opens Develop. Both press/release pairs
    // go into a single frame's raw input: kittest's queue dispatches one
    // event per 0.25s step, which egui's 0.3s double-click window can
    // never span. (A different cell than above, so the single click
    // can't pair with these.)
    let pos = harness
        .get_all_by_label("(no preview)")
        .nth(2)
        .unwrap()
        .rect()
        .center();
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(pos));
    for _ in 0..2 {
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            });
        }
    }
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[2]));
    assert_eq!(harness.state().session.module(), Module::Develop);
}

/// The Library grid shows the same compact `×N` version-count indicator
/// as the filmstrip (#276), and stays exactly one item per photo — a
/// two-version photo is still a single grid cell, just with the count
/// visible on it.
#[test]
fn library_grid_shows_version_count_indicator() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.create_version();
    app.reload_assets();

    let harness = library_harness(app);
    assert!(
        harness.query_by_label("×2").is_some(),
        "the two-version photo shows a ×2 indicator in the Library grid"
    );
    assert!(
        harness.query_by_label("×1").is_none(),
        "a single-version photo shows no version-count indicator at all"
    );
    // Still exactly 2 grid cells (one per photo), not 3 for the extra version.
    assert_eq!(harness.get_all_by_label("(no preview)").count(), 2);
}

#[test]
fn library_offers_relink_for_an_absent_unflagged_original() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let missing_path = dir.path().join("moved/original.arw");
    let (app, id) = app_with_asset_path(&missing_path);
    assert!(!missing_path.exists());
    assert!(!app.asset(id).unwrap().missing);

    let mut harness = library_harness(app);
    let tile_center = harness.get_by_label("(no preview)").rect().center();
    secondary_click(&mut harness, tile_center);

    assert!(harness.query_by_label("Find missing photo...").is_some());
    assert!(harness.query_by_label("Find missing folder...").is_some());
}

#[test]
fn library_does_not_treat_a_present_preview_failure_as_missing() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let present_path = dir.path().join("corrupt.arw");
    std::fs::write(&present_path, b"not a decodable raw").unwrap();
    let (app, id) = app_with_asset_path(&present_path);
    assert!(present_path.exists());
    assert!(!effective_missing(app.asset(id).unwrap()));

    let mut harness = library_harness(app);
    let tile_center = harness.get_by_label("(no preview)").rect().center();
    secondary_click(&mut harness, tile_center);

    assert!(harness.query_by_label("Find missing photo...").is_none());
    assert!(harness.query_by_label("Find missing folder...").is_none());
}

#[test]
fn develop_offers_immediate_recovery_for_an_absent_unflagged_original() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let missing_path = dir.path().join("moved/original.arw");
    let (mut app, id) = app_with_asset_path(&missing_path);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    assert!(!app.asset(id).unwrap().missing);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.develop_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();

    assert!(harness.query_by_label("Original file not found").is_some());
    let path_label = missing_path.display().to_string();
    assert!(harness.query_by_label(&path_label).is_some());
    assert!(harness.query_by_label("Find missing photo...").is_some());
    assert!(harness.query_by_label("Find missing folder...").is_some());
    assert!(
        !harness.state().preview_state.preview().is_rendering(),
        "known-absent originals should not start background rendering"
    );
}

#[test]
fn absent_folder_row_exposes_folder_recovery_before_rescan() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let missing_path = dir.path().join("moved-folder/original.arw");
    let (app, _id) = app_with_asset_path(&missing_path);

    let mut harness = library_harness(app);
    let row_center = harness.get_by_label("moved-folder (1) !").rect().center();
    secondary_click(&mut harness, row_center);

    assert!(harness.query_by_label("Find missing folder...").is_some());
    assert!(harness.query_by_label("Find missing photo...").is_none());
}

/// An app whose catalog holds one asset per given path, so `folder_tree`
/// builds a nested sidebar. Content hashes are made unique per row (the
/// catalog dedups by hash).
fn app_with_folder_paths(paths: &[&str], settings_path: PathBuf) -> RpeApp {
    let cat = Catalog::open_in_memory().unwrap();
    for (i, p) in paths.iter().enumerate() {
        let mut asset = fake_asset();
        asset.path = PathBuf::from(p);
        asset.filename = Path::new(p)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        asset.content_hash = format!("hash-{i}");
        cat.insert_asset(&asset).unwrap();
    }
    RpeApp::new_with_settings_path(cat, Some(settings_path))
}

/// Issue #231, full click-through: a folder's right-click "Remove from
/// catalog..." hides its photos (grid + sidebar), the confirmation
/// discloses the non-destructive behavior, "Hidden" lists it with a
/// Restore action, and Restore brings it back exactly.
#[test]
fn removing_a_folder_hides_it_and_restore_brings_it_back() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    let app = app_with_folder_paths(
        &[
            "/photos/tripA/a.arw",
            "/photos/tripA/b.arw",
            "/photos/tripB/c.arw",
        ],
        settings_path,
    );
    // `library_view` alone doesn't render the hide-folder confirmation —
    // like every modal overlay (delete, settings, import), it's rendered
    // at the top level alongside the active module — so this harness
    // renders both in one frame, matching `RpeApp::ui`'s real order.
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
            app.hide_folder_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();
    assert_eq!(harness.state().assets.len(), 3);
    assert!(
        harness.query_by_label("Hidden").is_none(),
        "nothing hidden yet"
    );

    let row_center = harness.get_by_label("tripA (2) !").rect().center();
    secondary_click(&mut harness, row_center);
    assert!(harness.query_by_label("Remove from catalog...").is_some());
    harness.get_by_label("Remove from catalog...").click();
    harness.run();

    // The confirmation names the count and discloses non-destructive
    // behavior before anything is actually hidden.
    assert!(harness
        .query_by_label("Remove “tripA” (2 photos) from the catalog?")
        .is_some());
    assert_eq!(harness.state().assets.len(), 3, "not yet hidden");
    harness.get_by_label("Remove from Catalog").click();
    harness.run();

    // tripA's photos are gone from the grid and its sidebar row, but the
    // rows and their develop state are intact (not deleted).
    assert!(harness.query_by_label("tripA (2) !").is_none());
    assert_eq!(
        harness.state().assets.len(),
        1,
        "tripA's 2 photos are hidden"
    );
    let hidden_ids: Vec<_> = harness.state().hidden_assets.iter().map(|a| a.id).collect();
    assert_eq!(hidden_ids.len(), 2);
    for id in &hidden_ids {
        let hidden = harness.state().session.catalog.get(*id).unwrap().unwrap();
        assert!(hidden.hidden);
        assert!(
            hidden.develop.is_identity(),
            "row and develop state are intact, just not listed"
        );
    }

    // Restorable from the Hidden section. "photos" (the recursive parent
    // bucket) and "tripA" (the leaf) both get a Restore button here since
    // tripA is the only hidden folder — sorted parent-before-child, so
    // the leaf's is the second; either restores the same 2 photos.
    assert!(harness.query_by_label("Hidden").is_some());
    assert!(harness.query_by_label("tripA (2)").is_some());
    harness.get_all_by_label("Restore").nth(1).unwrap().click();
    harness.run();

    assert!(harness.query_by_label("tripA (2) !").is_some());
    assert_eq!(harness.state().assets.len(), 3);
    assert!(harness.state().hidden_assets.is_empty());
    assert!(harness.query_by_label("Hidden").is_none());
}

// Synthetic assets point at paths that don't exist on disk, so every folder
// row carries the "!" missing-folder recovery marker (see
// `folder_recovery_available`). That's orthogonal to collapse; these labels
// just spell out the exact rendered text the harness queries.
#[test]
fn folder_tree_triangle_collapses_descendants_and_persists() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    // Two photos in the same subfolder → "photos" is the only parent
    // (the sole triangle); "2024" is a leaf. Hermetic config dir means the
    // app starts with nothing collapsed regardless of the dev's profile.
    let app = app_with_folder_paths(
        &["/photos/2024/a.arw", "/photos/2024/b.arw"],
        settings_path.clone(),
    );
    let mut harness = library_harness(app);
    assert!(harness
        .state()
        .settings_flow
        .settings
        .collapsed_folders
        .is_empty());

    // Both the parent and its descendant render initially.
    assert!(harness.query_by_label("photos (2) !").is_some());
    assert!(harness.query_by_label("2024 (2) !").is_some());

    // Clicking the collapse triangle hides the descendant and records the
    // collapse (keyed by the parent's own path) — without filtering.
    harness.get_by_label("▾").click();
    harness.run();
    assert!(
        harness
            .state()
            .settings_flow
            .settings
            .collapsed_folders
            .contains(&PathBuf::from("/photos")),
        "collapsing records the folder's own path"
    );
    assert!(
        harness.state().browse.library_filter().is_none(),
        "triangle must not filter"
    );
    assert!(
        harness.query_by_label("2024 (2) !").is_none(),
        "descendant row is hidden while the parent is collapsed"
    );
    assert!(harness.query_by_label("photos (2) !").is_some());

    // The collapse persisted to the hermetic settings.json, so a fresh
    // load sees it — this is what survives a restart (#230).
    let reloaded = Settings::load_from(&settings_path);
    assert!(reloaded
        .collapsed_folders
        .contains(&PathBuf::from("/photos")));

    // Expanding restores the descendant.
    harness.get_by_label("▸").click();
    harness.run();
    assert!(harness
        .state()
        .settings_flow
        .settings
        .collapsed_folders
        .is_empty());
    assert!(harness.query_by_label("2024 (2) !").is_some());
}

#[test]
fn folder_label_click_filters_without_collapsing() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    let app = app_with_folder_paths(&["/photos/2024/a.arw", "/photos/2024/b.arw"], settings_path);
    let mut harness = library_harness(app);

    // Clicking the label (not the triangle) filters the library and
    // leaves the collapse state untouched.
    harness.get_by_label("photos (2) !").click();
    harness.run();
    assert_eq!(
        harness.state().browse.library_filter(),
        Some(&LibraryFilter::Folder(rpe_catalog::FolderFilter::Known(
            PathBuf::from("/photos")
        )))
    );
    assert!(
        harness
            .state()
            .settings_flow
            .settings
            .collapsed_folders
            .is_empty(),
        "selecting a folder must not collapse it"
    );
    assert!(harness.query_by_label("2024 (2) !").is_some());
}

/// Collapsing a folder must hide *all* descendants, including ones that sort
/// after a same-parent sibling whose name orders before the path separator
/// ('-' < '/'), which would break a naive adjacency-based hide.
#[test]
fn collapsing_hides_non_adjacent_descendants() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    // Sorted by path: "/trip", "/trip-notes", "/trip/raw" — the sibling
    // "/trip-notes" sorts between "/trip" and its child "/trip/raw".
    let app = app_with_folder_paths(
        &["/trip/raw/a.arw", "/trip-notes/b.arw", "/trip/c.arw"],
        settings_path,
    );
    let mut harness = library_harness(app);
    assert!(harness.query_by_label("raw (1) !").is_some());

    harness
        .state_mut()
        .settings_flow
        .settings
        .collapsed_folders
        .insert(PathBuf::from("/trip"));
    harness.run();
    assert!(
        harness.query_by_label("raw (1) !").is_none(),
        "the non-adjacent child of a collapsed folder must still hide"
    );
    assert!(
        harness.query_by_label("trip-notes (1) !").is_some(),
        "an unrelated sibling stays visible"
    );
}

/// Headless harness rendering the pieces photo navigation flows through —
/// the Develop key handler, a text box (for the typing guard; the import
/// dialog's path field is the real-world instance, but it lives in an
/// overlay, so the harness renders a standalone one), and the filmstrip —
/// with real pointer/keyboard input.
fn filmstrip_harness(app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    let mut typed = String::new();
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.sync_working();
            app.handle_keys(&ctx);
            ui.add(egui::TextEdit::singleline(&mut typed).hint_text("import path"));
            app.filmstrip(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(640.0, 220.0));
    harness.run();
    harness
}

#[test]
fn filmstrip_panel_drag_resizes_within_bounds_and_survives_view_changes() {
    // Drive the real resizable `egui::Panel::bottom("filmstrip")` from
    // `develop_view`, including pointer input on its top separator. This
    // is the outermost headlessly drivable #323 surface: it proves the
    // user gesture, live thumbnail sizing, bounds, photo switches, and
    // fullscreen round-trip together.
    use egui::{Event, PointerButton};
    use egui_kittest::kittest::Queryable;

    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    // Set the viewport on the builder so the panel's persistent egui state
    // is initialized at the real test size, rather than at Harness's small
    // default and then carried over after `set_size`.
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .build_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.develop_view(ui, &ctx);
            },
            app,
        );
    harness.run();

    let initial = harness.state().preview_state.filmstrip().height();
    assert_eq!(
        initial, FILMSTRIP_DEFAULT_HEIGHT,
        "the first frame must preserve the pre-#323 default height"
    );
    // The fallback thumbnail is an accessibility Button labelled with the
    // filename. Its top is one standard egui panel margin below the
    // separator hit target.
    let photo_rect = harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "0.arw")
        .rect();
    let separator = egui::pos2(700.0, photo_rect.top() - 8.0);
    harness.event(Event::PointerMoved(separator));
    harness.step();
    harness.event(Event::PointerButton {
        pos: separator,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.event(Event::PointerMoved(separator - egui::vec2(0.0, 80.0)));
    harness.step();
    harness.event(Event::PointerButton {
        pos: separator - egui::vec2(0.0, 80.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();

    let resized = harness.state().preview_state.filmstrip().height();
    assert!(
        resized > initial + 50.0,
        "dragging the top edge upward must make the filmstrip taller: {initial} -> {resized}; photo={photo_rect:?}, separator={separator:?}"
    );
    assert!(
        (FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT).contains(&resized),
        "the dragged height must remain bounded, got {resized}"
    );
    assert_eq!(
        harness.state().filmstrip_thumb_height(),
        resized - FILMSTRIP_METADATA_ROW_HEIGHT,
        "thumbnail cell height must derive from the live panel height"
    );

    // Switching photos does not rebuild the layout state.
    harness.state_mut().session.set_active(ids[1]);
    harness.run();
    assert_eq!(
        harness.state().preview_state.filmstrip().height(),
        resized,
        "photo switches must preserve the chosen height"
    );

    // Fullscreen temporarily omits the panel but must not reset it.
    harness
        .state_mut()
        .preview_state
        .filmstrip_mut()
        .set_fullscreen(true);
    harness.run();
    assert_eq!(
        harness.state().preview_state.filmstrip().height(),
        resized,
        "fullscreen must retain the session-only height while the strip is hidden"
    );
    harness
        .state_mut()
        .preview_state
        .filmstrip_mut()
        .set_fullscreen(false);
    harness.run();
    assert_eq!(
        harness.state().preview_state.filmstrip().height(),
        resized,
        "leaving fullscreen must restore the chosen height"
    );
}

#[test]
fn filmstrip_panel_clamps_out_of_range_session_heights() {
    // Fresh panel state for each probe proves the `size_range` wiring
    // itself. The interaction test above proves a real separator drag;
    // these extremes pin the bounds without relying on egui accepting
    // several synthetic drags in one pointer session.
    for input in [
        FILMSTRIP_MIN_HEIGHT - 1_000.0,
        FILMSTRIP_MAX_HEIGHT + 1_000.0,
    ] {
        let (mut app, ids) = app_with_photos(1);
        app.session.set_active(ids[0]);
        app.preview_state.filmstrip_mut().set_height(input);
        let harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 900.0))
            .build_ui_state(
                |ui, app: &mut RpeApp| {
                    let ctx = ui.ctx().clone();
                    app.develop_view(ui, &ctx);
                },
                app,
            );
        let clamped = harness.state().preview_state.filmstrip().height();
        assert!(
            (FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT).contains(&clamped),
            "the panel must clamp an out-of-range session height, got {clamped}"
        );
        if input < FILMSTRIP_MIN_HEIGHT {
            assert!(clamped <= FILMSTRIP_DEFAULT_HEIGHT);
        } else {
            assert!(clamped >= FILMSTRIP_DEFAULT_HEIGHT);
        }
    }
}

#[test]
fn filmstrip_click_and_arrows_switch_photos_but_not_while_typing() {
    use egui_kittest::kittest::Queryable;
    let (app, ids) = app_with_photos(3);
    let mut harness = filmstrip_harness(app);

    // Click the third photo's cell. (Fake paths have no embedded preview,
    // so cells render as buttons labelled with the filename.)
    harness.get_by_label("2.arw").click();
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[2]));

    // Arrow keys step through the strip.
    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[1]));
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[2]));

    // While a text box has focus, plain-key shortcuts must not fire:
    // arrows stay in the text box and digits don't rate the photo.
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    harness.key_press(egui::Key::Num3);
    harness.run();
    assert_eq!(
        harness.state().session.active_id(),
        Some(ids[2]),
        "typing must not navigate"
    );
    assert_eq!(
        harness.state().asset(ids[2]).unwrap().cull.rating,
        0,
        "typing must not rate"
    );
}

/// #322 acceptance: a filmstrip right-click exposes the same Copy /
/// Reveal / Export / Delete rows as the Library grid, end to end through
/// real pointer input (not just the underlying resolver functions).
#[test]
fn filmstrip_right_click_exposes_copy_export_and_delete() {
    use egui_kittest::kittest::Queryable as _;
    let (app, _ids) = app_with_photos(3);
    let mut harness = filmstrip_harness(app);

    let tile_center = harness.get_by_label("0.arw").rect().center();
    secondary_click(&mut harness, tile_center);

    assert!(harness.query_by_label("Copy to folder...").is_some());
    assert!(harness.query_by_label("Reveal in file browser").is_some());
    assert!(harness.query_by_label("Export...").is_some());
    assert!(harness.query_by_label("Delete...").is_some());
}

/// #322: right-clicking a filmstrip photo that's *not* part of the
/// current selection acts only on that photo and leaves the existing
/// selection alone — same semantics `context_menu_targets` already gives
/// the Library grid.
#[test]
fn filmstrip_right_click_on_unselected_photo_targets_only_it() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, ids) = app_with_photos(3);
    app.session.select(vec![ids[0], ids[1]]);
    let mut harness = filmstrip_harness(app);

    // Right-click the third photo, which isn't part of the selection.
    let tile_center = harness.get_by_label("2.arw").rect().center();
    secondary_click(&mut harness, tile_center);
    harness.get_by_label("Delete...").click();
    harness.run();

    assert_eq!(
        harness
            .state()
            .overlays
            .delete_prompt
            .as_ref()
            .map(|p| p.ids.clone()),
        Some(vec![ids[2]]),
        "acts on only the clicked photo"
    );
    assert_eq!(
        harness.state().session.selection(),
        &[ids[0], ids[1]],
        "the existing selection must survive an unselected right-click"
    );
}

/// #322: the complementary selected-group path, driven through the actual
/// filmstrip menu rather than only the target resolver.
#[test]
fn filmstrip_right_click_on_selected_photo_targets_the_selection() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, ids) = app_with_photos(3);
    app.session.select(vec![ids[0], ids[1]]);
    let mut harness = filmstrip_harness(app);

    let tile_center = harness.get_by_label("0.arw").rect().center();
    secondary_click(&mut harness, tile_center);
    harness.get_by_label("Delete...").click();
    harness.run();

    assert_eq!(
        harness
            .state()
            .overlays
            .delete_prompt
            .as_ref()
            .map(|prompt| prompt.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "a selected tile targets the whole selection"
    );
    assert_eq!(
        harness.state().session.selection(),
        &[ids[0], ids[1]],
        "right-clicking must not disturb the selection"
    );
}

#[test]
fn batch_cull_targets_the_selection_and_collapses_on_clear() {
    let (mut app, ids) = app_with_photos(4);

    // Select every visible photo, then rate — all four get three stars.
    let order = app.visible_asset_ids();
    app.session.select_all(&order);
    assert_eq!(app.session.selection_len(), 4);
    app.rate_selection(3);
    for &id in &ids {
        assert_eq!(app.asset(id).unwrap().cull.rating, 3, "batch rate up");
    }

    // Pressing the same value toggles the whole selection back to zero,
    // with the direction decided by the active (primary) photo.
    app.rate_selection(3);
    for &id in &ids {
        assert_eq!(
            app.asset(id).unwrap().cull.rating,
            0,
            "batch rate toggles off"
        );
    }

    // Flagging is batched the same way.
    app.flag_selection(Flag::Pick);
    for &id in &ids {
        assert_eq!(app.asset(id).unwrap().cull.flag, Flag::Pick, "batch flag");
    }

    // Esc collapses to just the active photo; a rating then touches only it.
    app.session.clear_selection();
    assert_eq!(app.session.selection_len(), 1);
    let active = app.session.active_id().unwrap();
    app.rate_selection(5);
    assert_eq!(app.asset(active).unwrap().cull.rating, 5);
    for &id in &ids {
        if id != active {
            assert_eq!(
                app.asset(id).unwrap().cull.rating,
                0,
                "only active re-rated"
            );
        }
    }
}

#[test]
fn command_a_selects_all_and_a_rating_key_rates_the_whole_selection() {
    let (app, ids) = app_with_photos(4);
    let mut harness = filmstrip_harness(app);

    // Cmd/Ctrl+A selects every visible photo (App-context binding).
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run();
    assert_eq!(harness.state().session.selection_len(), 4);

    // One rating keystroke now rates the entire selection.
    harness.key_press(egui::Key::Num3);
    harness.run();
    for &id in &ids {
        assert_eq!(
            harness.state().asset(id).unwrap().cull.rating,
            3,
            "Cmd+A then a digit rates the whole selection"
        );
    }
}

#[test]
fn import_chord_opens_overlay_except_while_typing() {
    use egui_kittest::kittest::Queryable;
    let (app, _ids) = app_with_photos(1);
    let mut harness = filmstrip_harness(app);
    let import_chord = egui::Modifiers {
        shift: true,
        command: true,
        ..Default::default()
    };

    harness.key_press_modifiers(import_chord, egui::Key::I);
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "Ctrl/Cmd+Shift+I should open the import overlay"
    );

    // Close it, then focus the text box: the same chord must not reopen
    // it while typing (the typing guard covers App-context actions too).
    harness.state_mut().import_flow.overlay = None;
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness.key_press_modifiers(import_chord, egui::Key::I);
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_none(),
        "typing must suppress the import chord"
    );
}

/// A source folder with two files an import scan recognizes (garbage
/// bytes — probing them fails, which is fine: these tests exercise the
/// dialog's scan/select/import flow, not decoding).
fn import_source() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.arw"), b"garbage a").unwrap();
    std::fs::write(tmp.path().join("b.arw"), b"garbage bb").unwrap();
    tmp
}

/// A fresh overlay scanned over `dir`, on an app with an empty catalog.
fn scanned_overlay(app: &mut RpeApp, dir: &std::path::Path) -> ImportOverlay {
    let mut ov = ImportOverlay {
        dir: dir.display().to_string(),
        recursive: true,
        rolls: rpe_catalog::RollPolicy::Unpack,
        copy: false,
        copy_dest: String::new(),
        dated: true,
        extract_frames: false,
        rows: Vec::new(),
        scanned: false,
        error: None,
    };
    crate::import_flow::scan_into(&app.session.catalog, &mut ov);
    ov
}

#[test]
fn import_dialog_scans_and_imports_only_the_checked_subset() {
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);

    let mut ov = scanned_overlay(&mut app, src.path());
    assert_eq!(ov.rows.len(), 2, "both supported files scanned");
    assert!(
        ov.rows
            .iter()
            .all(|(c, checked)| *checked && !c.already_imported),
        "new files scan in checked"
    );

    // Uncheck b.arw; only a.arw may be attempted (it fails probing —
    // that's the point: exactly one attempt).
    ov.rows[1].1 = false;
    app.import_checked(&egui::Context::default(), &ov);
    pump_import_until_done(&mut app);
    assert!(
        app.status.contains("1 failed"),
        "only the checked file was attempted: {}",
        app.status
    );
}

/// Drive a background import to completion — the test-side stand-in for
/// the frame loop (probing is fast, but it still crosses a thread).
fn pump_import_until_done(app: &mut RpeApp) {
    for _ in 0..1000 {
        app.pump_import();
        if !app.import_flow.importer.is_busy() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("background import did not finish");
}

#[test]
fn already_imported_files_scan_in_unchecked() {
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    // Catalog an asset at a.arw's exact path (metadata is irrelevant).
    let mut fake = fake_asset();
    fake.path = src.path().join("a.arw");
    cat.insert_asset(&fake).unwrap();

    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    let flags: Vec<(bool, bool)> = ov
        .rows
        .iter()
        .map(|(c, checked)| (c.already_imported, *checked))
        .collect();
    assert_eq!(
        flags,
        [(true, false), (false, true)],
        "the catalogued file is grayed out, the new one is checked"
    );
}

#[test]
fn open_import_opens_a_blank_overlay_without_a_native_picker() {
    // Regression test for #75: opening import used to launch the native
    // folder picker (blocking, and unrunnable headless). It must now open
    // straight into a blank, unscanned overlay.
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    app.open_import_overlay();
    let ov = app
        .import_flow
        .overlay
        .as_ref()
        .expect("overlay should open");
    assert_eq!(ov.dir, "");
    assert!(!ov.scanned);
    assert!(ov.rows.is_empty());
}

#[test]
fn open_import_defaults_to_unpacking_and_extracting_burst_frames() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    app.open_import_overlay();
    let ov = app
        .import_flow
        .overlay
        .as_ref()
        .expect("overlay should open");
    assert_eq!(ov.rolls, rpe_catalog::RollPolicy::Unpack);
    assert!(
        ov.extract_frames,
        "extract-to-standalone-DNG should default on"
    );
}

#[test]
fn open_import_is_idempotent_while_overlay_is_open() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    app.import_flow.overlay = Some(ImportOverlay {
        dir: "sentinel".into(),
        recursive: true,
        rolls: rpe_catalog::RollPolicy::Unpack,
        copy: false,
        copy_dest: String::new(),
        dated: true,
        extract_frames: false,
        rows: Vec::new(),
        scanned: true,
        error: None,
    });

    // Reopening (e.g. the keyboard chord fired again) must not reset the
    // in-progress scan/selection.
    app.open_import_overlay();
    let ov = app.import_flow.overlay.as_ref().unwrap();
    assert_eq!(ov.dir, "sentinel", "existing overlay state must survive");
    assert!(ov.scanned);
}

#[test]
fn import_dialog_ui_unchecks_and_imports_through_real_widgets() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    app.import_flow.overlay = Some(ov);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
            app.pump_import();
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();

    // Uncheck b.arw via its checkbox, then press the Import button.
    harness.get_by_label("b.arw").click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    // The import runs on a worker thread now: step (don't `run`, which
    // panics past max_steps while repaints stream in) until it lands.
    for _ in 0..1000 {
        harness.step();
        if !harness.state().import_flow.importer.is_busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    assert!(
        harness.state().import_flow.overlay.is_none(),
        "dialog closes on import"
    );
    assert!(
        harness.state().status.contains("1 failed"),
        "only a.arw was attempted: {}",
        harness.state().status
    );
}

#[test]
fn import_button_is_disabled_while_an_import_runs() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    app.import_flow.overlay = Some(ov);
    // A hand-driven in-flight import (the sender stays open → busy).
    let (importer, _tx, _cancel) = import::hand_driven(5);
    app.import_flow.importer = importer;

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.step();

    // Everything is checked, but Import must stay disabled: clicking it
    // does nothing while another import is running.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    harness.step();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "dialog stays open; the click was ignored"
    );
}

/// Copy mode end-to-end through the real background pipeline: the copy
/// lands under the destination, the catalog points at it (not the
/// source), and the choice is remembered for the next dialog.
#[test]
fn copy_mode_imports_copies_through_the_background_pipeline() {
    let Some(roll) =
        rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"]).map(|mut v| v.remove(0))
    else {
        return;
    };
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    std::fs::copy(&roll, src.path().join("IMG_0001.CR3")).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let mut ov = scanned_overlay(&mut app, src.path());
    ov.rolls = rpe_catalog::RollPolicy::First;
    ov.copy = true;
    ov.copy_dest = dest.path().display().to_string();

    app.import_checked(&egui::Context::default(), &ov);
    pump_import_until_done(&mut app);

    assert!(
        app.status.contains("copied 1 file(s)"),
        "status reports the copy: {}",
        app.status
    );
    assert_eq!(app.assets.len(), 1);
    let path = &app.assets[0].path;
    assert!(
        path.starts_with(dest.path()) && path.is_file(),
        "catalog points at the landed copy: {}",
        path.display()
    );
    assert!(
        matches!(
            app.import_flow.file_handling,
            rpe_catalog::FileHandling::Copy { .. }
        ),
        "the choice is remembered for the next dialog"
    );
}

/// Choosing Copy without a destination disables Import; filling the
/// destination re-enables it.
#[test]
fn copy_mode_ui_requires_a_destination() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let mut ov = scanned_overlay(&mut app, src.path());
    ov.copy = true;
    ov.copy_dest = String::new();
    app.import_flow.overlay = Some(ov);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
            app.pump_import();
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();

    // No destination: the Import click is ignored (button disabled).
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "dialog stays open without a copy destination"
    );

    // With a destination the same click goes through.
    let dest = tempfile::tempdir().unwrap();
    harness
        .state_mut()
        .import_flow
        .overlay
        .as_mut()
        .unwrap()
        .copy_dest = dest.path().display().to_string();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    // Garbage files fail probing, but the import still runs and closes
    // the dialog — step until the worker finishes.
    for _ in 0..1000 {
        harness.step();
        if !harness.state().import_flow.importer.is_busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        harness.state().import_flow.overlay.is_none(),
        "dialog closes once a destination is set"
    );
    assert!(
        harness.state().status.contains("2 failed"),
        "garbage sources fail probing before any copy: {}",
        harness.state().status
    );
}

#[test]
fn import_dialog_ui_uncheck_all_disables_import() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    app.import_flow.overlay = Some(ov);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();

    harness.get_by_label("Uncheck all").click();
    harness.run();
    // With nothing checked the Import button is disabled: clicking it
    // must not import or close the dialog.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "dialog stays open; nothing was importable"
    );
    let checked = harness
        .state()
        .import_flow
        .overlay
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .filter(|(_, c)| *c)
        .count();
    assert_eq!(checked, 0);

    // Check all restores the selection.
    harness.get_by_label("Check all").click();
    harness.run();
    let checked = harness
        .state()
        .import_flow
        .overlay
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .filter(|(_, c)| *c)
        .count();
    assert_eq!(checked, 2);
}

/// Headless harness rendering just the Settings overlay, opened up front
/// so tests can jump straight to driving its widgets.
fn settings_overlay_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    app.open_settings_overlay();
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.settings_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();
    harness
}

#[test]
fn updates_tab_toggle_applies_and_persists_on_done() {
    use egui_kittest::kittest::Queryable;
    let config = tempfile::tempdir().unwrap();
    let settings_path = config.path().join("settings.json");
    let keymap_path = config.path().join("keybindings.txt");
    let (mut app, _ids) = app_with_photos(1);
    app.settings_flow.settings = Settings::default();
    app.settings_flow.settings_path = Some(settings_path.clone());
    app.settings_flow.keymap_path = Some(keymap_path.clone());
    let starting = app.settings_flow.settings.auto_check_updates;
    let mut harness = settings_overlay_harness(app);

    harness.get_by_label("Updates").click();
    harness.run();

    // The current channel is shown read-only alongside the toggle.
    assert!(harness.query_by_label("Channel:").is_some());

    harness
        .get_by_label("Automatically check for updates")
        .click();
    harness.run();
    assert_eq!(
        harness
            .state()
            .overlays
            .settings
            .as_ref()
            .unwrap()
            .auto_check_updates,
        !starting,
        "checkbox click flips the editable copy"
    );
    // Not yet saved: the app's own settings are untouched until Apply/Done.
    assert_eq!(
        harness.state().settings_flow.settings.auto_check_updates,
        starting
    );

    harness.get_by_label("Done").click();
    harness.run();
    assert_eq!(
        harness.state().settings_flow.settings.auto_check_updates,
        !starting,
        "Done applies and saves the toggle"
    );
    assert!(
        harness.state().overlays.settings.is_none(),
        "Done closes the overlay"
    );
    assert_eq!(
        Settings::load_from(&settings_path).auto_check_updates,
        !starting,
        "Done persists the toggle to the injected settings path"
    );
    assert!(
        keymap_path.is_file(),
        "Done persists keybindings to the injected path"
    );
}

#[test]
fn updates_tab_cancel_discards_the_toggle() {
    use egui_kittest::kittest::Queryable;
    let (app, _ids) = app_with_photos(1);
    let starting = app.settings_flow.settings.auto_check_updates;
    let mut harness = settings_overlay_harness(app);

    harness.get_by_label("Updates").click();
    harness.run();
    harness
        .get_by_label("Automatically check for updates")
        .click();
    harness.run();

    harness.get_by_label("Cancel").click();
    harness.run();
    // Dirty state prompts a discard confirmation instead of closing outright.
    harness.get_by_label("Discard").click();
    harness.run();

    assert_eq!(
        harness.state().settings_flow.settings.auto_check_updates,
        starting,
        "cancelling never saves"
    );
    assert!(harness.state().overlays.settings.is_none());
}

// ---- manual update check (#180) ---------------------------------------
//
// The Available/Failed cases only need to prove the Updates tab renders
// each `UpdateCheckOutcome` correctly, so they drive `update_checker`
// directly through `update_check::hand_driven` (no thread, no network) —
// the worker plumbing itself is already covered end-to-end by
// `update_check::tests`. One real click-through test (`check_now_reports_
// up_to_date`, below) exercises the full path: click -> `start_update_
// check` -> `GitLabReleaseFeed::from_env` -> real HTTP round-trip against
// a throwaway local `TcpListener` (via `RPE_UPDATE_FEED_BASE_URL`, see
// rpe-update::gitlab). The listener itself is
// `rpe_update::test_support`, shared with that crate's own
// `tests/gitlab_feed.rs` rather than reimplemented here.
use rpe_update::test_support::{http_ok_json, serve_once};

/// Processes a queued `Check now` click (which starts the background
/// checker) and then runs `harness` until it finishes, or a generous cap
/// of frames elapses — the same "keep pumping until the background worker
/// reports back" idiom the import/export tests use for their own workers.
/// The `settings_overlay_ui`-only render closure never calls
/// `pump_update_check` (only the real `RpeApp::ui` frame loop does), so
/// this drives it directly each iteration, standing in for that frame.
fn run_until_check_finishes(harness: &mut egui_kittest::Harness<'static, RpeApp>) {
    // A bare `run()` panics once the spinner's repaint request pushes past
    // its max-steps guard, so every step below uses `run_steps(1)`.
    harness.run_steps(1); // processes the click, which calls start_update_check
    for _ in 0..200 {
        harness.state_mut().pump_update_check();
        if !harness.state().update_flow.checker.is_busy() {
            harness.run_steps(1);
            return;
        }
        harness.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("update check did not finish in time");
}

fn release_json(tag: &str) -> String {
    format!(
        "[{{\"tag_name\":\"{tag}\",\"description\":\"Notes: something changed.\",\"assets\":{{\"links\":[]}}}}]"
    )
}

#[test]
fn check_now_reports_up_to_date() {
    use egui_kittest::kittest::Queryable;
    let current_tag = format!("v{}", env!("CARGO_PKG_VERSION"));
    let body = http_ok_json(&release_json(&current_tag));
    let base_url = serve_once(Box::leak(body.into_boxed_str()));

    let (mut app, _ids) = app_with_photos(1);
    app.update_flow.feed_base_url = Some(base_url);
    let mut harness = settings_overlay_harness(app);
    harness.get_by_label("Updates").click();
    harness.run();

    harness.get_by_label("Check now").click();
    run_until_check_finishes(&mut harness);

    assert!(matches!(
        harness.state().update_flow.last_check,
        Some(UpdateCheckOutcome::UpToDate)
    ));
    assert!(harness.state().update_flow.state.last_check.is_some());
    harness.run();
    assert!(harness
        .query_by_label("RawPhotoEditor is up to date.")
        .is_some());
}

/// Drives the Updates tab's `Available` rendering directly through the
/// hand-driven `update_checker` seam — no thread or network, since only
/// the render path (not the worker plumbing) is under test here.
#[test]
fn updates_tab_renders_an_available_outcome_with_a_release_link() {
    use egui_kittest::kittest::Queryable;
    let (app, _ids) = app_with_photos(1);
    let mut harness = settings_overlay_harness(app);
    harness.get_by_label("Updates").click();
    harness.run();

    let (checker, tx) = update_check::hand_driven();
    harness.state_mut().update_flow.checker = checker;
    let release = rpe_update::Release {
        tag_name: "v999.0.0".into(),
        html_url: "https://gitlab.com/asheptunov/spiteroom-releases/-/releases/v999.0.0".into(),
        body: "Notes: something changed.".into(),
        assets: vec![rpe_update::ReleaseAsset {
            name: "RawPhotoEditor-999.0.0-x64.msi".into(),
            browser_download_url: "https://example.invalid/msi".into(),
            size: 1,
        }],
    };
    tx.send(UpdateCheckOutcome::Available {
        version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
        release,
    })
    .unwrap();
    harness.state_mut().pump_update_check();
    harness.run();

    match &harness.state().update_flow.last_check {
        Some(UpdateCheckOutcome::Available { version, release }) => {
            assert_eq!(version.to_string(), "999.0.0");
            assert!(release.html_url.ends_with("v999.0.0"));
        }
        _ => panic!("expected Available"),
    }
    assert!(harness
        .query_by_label("Update available: v999.0.0")
        .is_some());
    assert!(harness.query_by_label("View release page").is_some());
    // The one-click Install button renders alongside the release link.
    assert!(harness.query_by_label("Install update").is_some());
}

/// Drives the Updates tab's `Failed` rendering directly through the
/// hand-driven `update_checker` seam, same rationale as the `Available`
/// test above.
#[test]
fn updates_tab_renders_a_failed_outcome_explicitly() {
    use egui_kittest::kittest::Queryable as _;
    let (app, _ids) = app_with_photos(1);
    let mut harness = settings_overlay_harness(app);
    harness.get_by_label("Updates").click();
    harness.run();

    let (checker, tx) = update_check::hand_driven();
    harness.state_mut().update_flow.checker = checker;
    tx.send(UpdateCheckOutcome::Failed("no network".into()))
        .unwrap();
    harness.state_mut().pump_update_check();
    harness.run();

    match &harness.state().update_flow.last_check {
        Some(UpdateCheckOutcome::Failed(_)) => {}
        _ => panic!("expected Failed"),
    }
    // A failed check must not silently look like success in the tab: the
    // status bar names the failure explicitly (the exact wording is
    // exercised at the unit level in `update_check::tests`).
    assert!(harness.state().status.contains("Update check failed"));
}

// ---- startup auto-check (#181) -----------------------------------------
//
// The throttle/dismissal math itself is pure and unit-tested headlessly in
// `settings::tests`; these drive `RpeApp`'s own state transitions —
// `maybe_start_auto_check`'s once-per-launch gating, a silent failure
// staying out of the status bar/`last_update_check`, and dismissal
// suppressing the toast — directly against the app struct rather than
// through a full `app.ui` frame (no existing harness drives that, and none
// of this needs real rendering).

#[test]
fn auto_check_does_not_start_when_the_setting_is_off() {
    let (mut app, _ids) = app_with_photos(1);
    app.settings_flow.settings.auto_check_updates = false;
    let ctx = egui::Context::default();

    app.maybe_start_auto_check(&ctx);

    assert!(!app.update_flow.checker.is_busy());
    assert!(app.update_flow.auto_check_started);
}

#[test]
fn auto_check_does_not_start_when_throttled_by_a_recent_check() {
    let (mut app, _ids) = app_with_photos(1);
    app.settings_flow.settings.auto_check_updates = true;
    app.update_flow.state.last_check = Some(chrono::Utc::now().to_rfc3339());
    let ctx = egui::Context::default();

    app.maybe_start_auto_check(&ctx);

    assert!(!app.update_flow.checker.is_busy());
}

#[test]
fn auto_check_starts_once_when_due_and_never_again_this_launch() {
    let (mut app, _ids) = app_with_photos(1);
    app.settings_flow.settings.auto_check_updates = true;
    app.update_flow.state.last_check = None;
    let ctx = egui::Context::default();

    app.maybe_start_auto_check(&ctx);
    assert!(app.update_flow.checker.is_busy(), "a due check starts");
    assert!(app.update_flow.check_silent, "the startup check is silent");

    // Finish the in-flight check so a second call isn't just a no-op
    // because `update_checker.is_busy()` — the real guard under test is
    // `auto_check_started`, not "checker happens to still be running".
    let (checker, tx) = update_check::hand_driven();
    app.update_flow.checker = checker;
    tx.send(UpdateCheckOutcome::UpToDate).unwrap();
    app.pump_update_check();
    assert!(!app.update_flow.checker.is_busy());

    app.maybe_start_auto_check(&ctx);
    assert!(
        !app.update_flow.checker.is_busy(),
        "auto-check never fires twice in one launch"
    );
}

#[test]
fn a_manual_check_racing_an_in_flight_silent_check_still_surfaces_its_failure() {
    // Regression: `start_update_check` used to return early on the
    // `is_busy()` guard *before* updating `update_check_silent`, so a
    // manual click that raced an in-flight silent auto-check inherited
    // the auto-check's silence — a user-requested check's failure would
    // vanish with no feedback that anything happened.
    let (mut app, _ids) = app_with_photos(1);
    app.settings_flow.settings.auto_check_updates = true;
    app.update_flow.state.last_check = None;
    let ctx = egui::Context::default();

    app.maybe_start_auto_check(&ctx);
    assert!(app.update_flow.checker.is_busy());
    assert!(app.update_flow.check_silent);

    // The user clicks "Check now" while the silent auto-check is still
    // in flight; the click is a no-op on the busy checker, but it must
    // still flip the in-flight check over to non-silent.
    app.start_update_check(&ctx, false);
    assert!(
        !app.update_flow.check_silent,
        "a manual click racing a silent check must un-silence it"
    );

    let (checker, tx) = update_check::hand_driven();
    app.update_flow.checker = checker;
    tx.send(UpdateCheckOutcome::Failed("no network".into()))
        .unwrap();
    app.pump_update_check();

    assert!(
        matches!(
            app.update_flow.last_check,
            Some(UpdateCheckOutcome::Failed(_))
        ),
        "the race must not swallow the failure the user asked for"
    );
    assert!(app.status.contains("Update check failed"));
}

#[test]
fn a_silent_auto_check_failure_stays_out_of_the_status_bar() {
    let (mut app, _ids) = app_with_photos(1);
    let starting_status = app.status.clone();
    // `update_state` loads real, machine-local state (other tests in this
    // suite may have already stamped a `last_check`), so assert the
    // failure leaves it exactly as loaded rather than assuming `None`.
    let starting_last_check = app.update_flow.state.last_check.clone();
    let (checker, tx) = update_check::hand_driven();
    app.update_flow.checker = checker;
    app.update_flow.check_silent = true;
    tx.send(UpdateCheckOutcome::Failed("no network".into()))
        .unwrap();

    app.pump_update_check();

    assert!(
        app.update_flow.last_check.is_none(),
        "a silent failure never becomes the shown outcome"
    );
    assert_eq!(
        app.status, starting_status,
        "a silent failure leaves the status bar untouched"
    );
    assert_eq!(
        app.update_flow.state.last_check, starting_last_check,
        "a failed check never stamps a last-check time, silent or not"
    );
}

#[test]
fn a_manual_check_failure_still_surfaces_to_the_status_bar() {
    let (mut app, _ids) = app_with_photos(1);
    let (checker, tx) = update_check::hand_driven();
    app.update_flow.checker = checker;
    app.update_flow.check_silent = false;
    tx.send(UpdateCheckOutcome::Failed("no network".into()))
        .unwrap();

    app.pump_update_check();

    assert!(matches!(
        app.update_flow.last_check,
        Some(UpdateCheckOutcome::Failed(_))
    ));
    assert!(app.status.contains("Update check failed"));
}

#[test]
fn a_silent_auto_check_that_finds_an_update_still_surfaces_it() {
    // Only failures stay silent — an `Available` result from the startup
    // check must still populate `last_update_check` so the passive toast
    // (rendered from that field, not from `update_check_silent`) can show.
    let (mut app, _ids) = app_with_photos(1);
    let (checker, tx) = update_check::hand_driven();
    app.update_flow.checker = checker;
    app.update_flow.check_silent = true;
    tx.send(UpdateCheckOutcome::Available {
        version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
        release: rpe_update::Release {
            tag_name: "v999.0.0".into(),
            html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.0.0".into(),
            body: String::new(),
            assets: vec![],
        },
    })
    .unwrap();

    app.pump_update_check();

    assert!(matches!(
        app.update_flow.last_check,
        Some(UpdateCheckOutcome::Available { .. })
    ));
    assert!(app.update_flow.state.last_check.is_some());
}

#[test]
fn dismiss_update_persists_the_skipped_version_and_suppresses_the_toast() {
    let (mut app, _ids) = app_with_photos(1);
    let version = rpe_update::Version::parse_tag("v999.0.0").unwrap();

    app.dismiss_update(&version);

    assert_eq!(
        app.update_flow.state.skipped_version.as_deref(),
        Some("999.0.0")
    );
    assert!(settings::is_dismissed(
        &version,
        app.update_flow.state.skipped_version.as_deref()
    ));
}

#[test]
fn update_toast_ui_renders_for_an_undismissed_available_outcome() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, _ids) = app_with_photos(1);
    // `update_state` loads real, machine-local state that other tests in
    // this suite may run concurrently with, so pin it to a known value
    // rather than trust whatever happens to be on disk right now.
    app.update_flow.state.skipped_version = None;
    app.update_flow.last_check = Some(UpdateCheckOutcome::Available {
        version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
        release: rpe_update::Release {
            tag_name: "v999.0.0".into(),
            html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.0.0".into(),
            body: String::new(),
            assets: vec![],
        },
    });
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.update_toast_ui(&ctx);
        },
        app,
    );
    harness.run();

    assert!(harness
        .query_by_label("Update available: v999.0.0")
        .is_some());
}

#[test]
fn update_toast_ui_stays_hidden_once_that_version_is_dismissed() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, _ids) = app_with_photos(1);
    let version = rpe_update::Version::parse_tag("v999.0.0").unwrap();
    app.update_flow.last_check = Some(UpdateCheckOutcome::Available {
        version,
        release: rpe_update::Release {
            tag_name: "v999.0.0".into(),
            html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.0.0".into(),
            body: String::new(),
            assets: vec![],
        },
    });
    // Set the dismissal on the in-memory state directly rather than via
    // `dismiss_update` (which also writes the shared real
    // `update_state.json`, racing other tests' reads/writes of that file)
    // — only the render behavior is under test here.
    app.update_flow.state.skipped_version = Some(version.to_string());
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.update_toast_ui(&ctx);
        },
        app,
    );
    harness.run();

    assert!(harness
        .query_by_label("Update available: v999.0.0")
        .is_none());
}

#[test]
fn update_toast_ui_notifies_again_for_a_newer_version_than_the_dismissed_one() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, _ids) = app_with_photos(1);
    app.update_flow.state.skipped_version = Some("999.0.0".to_string());
    app.update_flow.last_check = Some(UpdateCheckOutcome::Available {
        version: rpe_update::Version::parse_tag("v999.1.0").unwrap(),
        release: rpe_update::Release {
            tag_name: "v999.1.0".into(),
            html_url: "https://github.com/asheptunov/raw-photo-editor/releases/tag/v999.1.0".into(),
            body: String::new(),
            assets: vec![],
        },
    });
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.update_toast_ui(&ctx);
        },
        app,
    );
    harness.run();

    assert!(harness
        .query_by_label("Update available: v999.1.0")
        .is_some());
}

/// Only a drift guard now (#8): `library_view` renders sections via
/// `group_sections` and a locally built id-to-path map, but the test suite
/// still asserts this agrees with `visible_asset_ids` and
/// `visible_assets_ordered` so the three can't quietly diverge. Lives here
/// rather than as a `#[cfg(test)]` method on `RpeApp` (#389) so production
/// code carries no test-only surface.
fn visible_items(app: &RpeApp) -> Vec<(AssetId, PathBuf)> {
    app.visible_assets_ordered()
        .into_iter()
        .map(|a| (a.id, a.path.clone()))
        .collect()
}

/// Test convenience for `RpeApp::group_sections` over a freshly computed
/// visible list. Production code calls `group_sections` directly so it can
/// reuse a `visible_assets_ordered()` it already computed this frame.
fn visible_sections(app: &RpeApp) -> Vec<(String, Vec<AssetId>)> {
    app.group_sections(&app.visible_assets_ordered())
}

// --- #393: the `4958a84` sync invariant -------------------------------------
//
// `working.crop` and the open crop overlay's `crop` are two copies of one
// fact. Commit `4958a84` shipped because undo inside crop mode mutated the
// first while the overlay still held the second, then wrote the stale rect
// back. `DevelopVersionState::replace_working` now performs the resync as part
// of the same operation, so the sync cannot be forgotten by a new caller.
// These tests pin the invariant directly, without an `egui_kittest` harness.

/// Undo with a crop overlay open must leave the overlay showing the *undone*
/// crop, not the pre-undo one. This is the exact `4958a84` regression.
#[test]
fn undo_inside_crop_mode_does_not_leave_the_overlay_stale() {
    let (mut app, _ids) = app_with_photos(1);

    let first = Crop {
        x: 0.125,
        y: 0.25,
        width: 0.25,
        height: 0.5,
        angle: 0.0,
    };
    app.develop.working_mut().crop = Some(first);
    app.stage_working(DevelopAction::Crop);
    app.commit_edit();

    let second = Crop {
        x: 0.5,
        y: 0.5,
        width: 0.25,
        height: 0.25,
        angle: 0.0,
    };
    app.develop.working_mut().crop = Some(second);
    app.stage_working(DevelopAction::Crop);
    app.commit_edit();

    app.enter_crop_mode();
    assert_eq!(app.crop_edit().unwrap().crop, second);

    app.undo();

    assert_eq!(
        app.develop.working().crop,
        Some(first),
        "undo must roll the edit buffer back to the first crop"
    );
    assert_eq!(
        app.crop_edit().unwrap().crop,
        first,
        "the open crop overlay must follow `working`, not hold the stale rect \
         it would otherwise write back on confirm (4958a84)"
    );

    // Confirming now must persist the undone rect. Before the fix, the stale
    // overlay copy wrote `second` straight back over the undo.
    app.confirm_crop();
    assert_eq!(app.develop.working().crop, Some(first));
}

/// Redo has the same shape as undo and shipped the same way.
#[test]
fn redo_inside_crop_mode_does_not_leave_the_overlay_stale() {
    let (mut app, _ids) = app_with_photos(1);

    let target = Crop {
        x: 0.25,
        y: 0.25,
        width: 0.5,
        height: 0.5,
        angle: 0.0,
    };
    app.develop.working_mut().crop = Some(target);
    app.stage_working(DevelopAction::Crop);
    app.commit_edit();

    app.enter_crop_mode();
    app.undo();
    assert_eq!(app.develop.working().crop, None);
    assert!(app.crop_edit().unwrap().crop.is_full_frame());

    app.redo();
    assert_eq!(app.develop.working().crop, Some(target));
    assert_eq!(
        app.crop_edit().unwrap().crop,
        target,
        "redo must resync the open overlay too"
    );
}

/// `replace_working` is the structural guarantee: every wholesale replacement
/// resyncs an open overlay, because the resync needs the `&mut CanvasMode` the
/// caller must hand over to spell the call at all.
#[test]
fn replace_working_resyncs_an_open_crop_overlay() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_crop_mode();

    let next = DevelopSettings {
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.3,
            height: 0.4,
            angle: 0.0,
        }),
        ..DevelopSettings::default()
    };
    app.develop.replace_working(next.clone(), &mut app.canvas);

    assert_eq!(app.crop_edit().unwrap().crop, next.crop.unwrap());
    assert!(
        app.crop_edit().unwrap().active.is_none(),
        "an in-progress drag is dropped — its base state no longer exists"
    );
}

/// The mask half of the same invariant: replacing `working` with fewer masks
/// must clamp the open session's active index rather than leave it dangling.
#[test]
fn replace_working_clamps_an_open_mask_session() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_brush_mask();
    app.add_brush_mask();
    assert_eq!(app.mask_edit().unwrap().active, Some(1));

    // Drop back to a single mask: the session's index 1 is now out of range.
    let mut fewer = app.develop.working().clone();
    fewer.masks.truncate(1);
    app.develop.replace_working(fewer, &mut app.canvas);

    assert_eq!(
        app.mask_edit().unwrap().active,
        Some(0),
        "the active mask index must be clamped into range"
    );
    assert!(!app.mask_edit().unwrap().painting);
    assert!(app.mask_edit().unwrap().overlay.is_none());
}

/// `clear_for_photo_switch` replaces `sync_working`'s nine-field hand clear.
/// A field that joins the cluster is cleared here once, not at every caller.
#[test]
fn clear_for_photo_switch_clears_the_whole_version_cluster() {
    let (mut app, ids) = app_with_photos(2);

    app.develop.selected_history = Some(1);
    app.develop.pending_restore = Some(2);
    app.develop.snapshot_rename.begin(3, "snapshot draft");
    app.develop.version_rename.begin(4, "version draft");

    app.session.set_active(ids[1]);
    app.sync_working();

    assert_eq!(app.develop.working_id, Some(ids[1]));
    assert!(app.develop.selected_history.is_none());
    assert!(app.develop.pending_restore.is_none());
    assert!(app.develop.snapshot_rename.target().is_none());
    assert!(app.develop.version_rename.target().is_none());
    assert_eq!(
        app.develop.snapshot_rename.peek(),
        "",
        "the typed text goes with its target"
    );
    assert_eq!(app.develop.version_rename.peek(), "");
}
