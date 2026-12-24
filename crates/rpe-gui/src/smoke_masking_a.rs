use super::smoke_helpers::*;
use super::*;
use rpe_catalog::{Catalog, Module};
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
    use rpe_core::{CpuRenderer, DecodedRaw, RenderParams, Renderer};

    let (mut app, _) = app_in_develop();
    let mut active = Mask::from_geometry(MaskGeometry::Raster {
        width: 1,
        height: 1,
        data: vec![255],
        source: None,
        frame: None,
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
        dng_baseline_ev: None,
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
        ..OpenReport::default()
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
