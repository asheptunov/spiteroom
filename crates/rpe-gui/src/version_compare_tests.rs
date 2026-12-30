use super::*;
use crate::smoke_helpers::app_in_develop;
use egui_kittest::{kittest::Queryable, Harness};

fn two() -> (RpeApp, AssetId, DevelopVersionId) {
    let (mut app, photo) = app_in_develop();
    let first = app.develop.working_version.unwrap();
    app.create_version();
    (app, photo, first)
}

#[test]
fn opening_and_closing_does_not_switch_or_save_a_version() {
    let (mut app, photo, other) = two();
    let current = app.develop.working_version.unwrap();
    let saved = app.session.catalog.develop_versions(photo).unwrap();
    let selected = app.session.selection().to_vec();
    app.develop.working_mut().exposure = 1.5;
    let working = app.develop.working().clone();
    let prior = app.comparison();
    assert!(!open(&mut app, current));
    assert!(!open(&mut app, -1));
    assert!(open(&mut app, other));
    assert_eq!(app.comparison().shell, ComparisonShell::Split);
    assert_eq!(rows(&app).unwrap().map(|v| v.id), [other, current]);
    assert!(crate::v2_develop::leave_comparison(&mut app));
    assert_eq!(app.comparison(), prior);
    assert_eq!(app.session.selection(), selected);
    assert_eq!(app.develop.working(), &working);
    assert_eq!(app.develop.working_version, Some(current));
    assert_eq!(
        app.session
            .catalog
            .active_develop_version(photo)
            .unwrap()
            .id,
        current
    );
    assert_eq!(app.session.catalog.develop_versions(photo).unwrap(), saved);
}

#[test]
fn rename_and_delete_follow_the_reference_id() {
    let (mut app, _, primary) = two();
    let other = app.develop.working_version.unwrap();
    app.select_version(primary);
    assert!(open(&mut app, other));
    app.begin_rename_version(other, "First");
    *app.develop.version_rename.buffer_for(other) = "Twilight".into();
    app.rename_version(other);
    assert_eq!(rows(&app).unwrap()[0].name, "Twilight");
    app.delete_version(other);
    assert_eq!(active(&app), None);
    assert_eq!(app.comparison().shell, ComparisonShell::Single);
    assert_eq!(app.develop.working_version, Some(primary));
}

#[test]
fn refreshed_version_list_invalidates_deleted_reference() {
    let (mut app, photo, primary) = two();
    let other = app.develop.working_version.unwrap();
    app.select_version(primary);
    assert!(open(&mut app, other));
    app.session
        .catalog
        .delete_develop_version(photo, other)
        .unwrap();
    let current = app.session.catalog.active_develop_version(photo).unwrap();
    app.load_version_state(photo, current);
    assert!(app.preview_state.versions.is_none());
    assert_eq!(app.comparison().shell, ComparisonShell::Single);
}

#[test]
fn compare_is_only_on_inactive_new_ui_versions() {
    for (theme, width) in [(egui::Theme::Light, 300.), (egui::Theme::Dark, 370.)] {
        let (mut app, _, other) = two();
        app.set_develop_tool_mode(DevelopToolMode::Versions);
        let name = app.develop.develop_versions[0].name.clone();
        let edited = app.develop.develop_versions[1].name.clone();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                crate::v2::enable(ui.ctx(), true);
                app.versions_controls(ui);
            },
            app,
        );
        h.ctx.set_theme(theme);
        h.set_size(egui::vec2(width, 800.));
        h.run_steps(8);
        assert!(h
            .query_by_label(&format!("Compare with {edited}"))
            .is_none());
        let compare = format!("Compare with {name}");
        let icon = h.get_by_label(&compare);
        assert!(icon.rect().right() <= width);
        icon.click();
        h.run_steps(8);
        assert_eq!(active(h.state()), Some(other));
        h.get_by_label(&format!("Stop comparing {name}")).click();
        h.run_steps(8);
        assert!(active(h.state()).is_none());
    }
}

#[test]
fn changing_canvas_or_version_ends_the_comparison() {
    let (mut app, _, other) = two();
    assert!(open(&mut app, other));
    app.enter_crop_mode();
    assert!(active(&app).is_none());
    app.set_develop_tool_mode(DevelopToolMode::Edit);
    assert!(open(&mut app, other));
    app.enter_mask_mode();
    assert!(active(&app).is_none());
    app.exit_mask_mode();
    assert!(open(&mut app, other));
    app.select_version(other);
    assert!(active(&app).is_none());
}

#[test]
fn keyboard_compare_and_escape_return_to_the_edited_version() {
    use crate::a11y_harness::{focus, launch, press};
    use egui::{accesskit::Role, Key};
    let (app, _, other) = two();
    let current = app.develop.working_version;
    let name = app.develop.develop_versions[0].name.clone();
    let mut h = launch(app, true);
    focus(&mut h, Role::Button, "Versions");
    press(&mut h, Key::Enter);
    focus(&mut h, Role::Button, &format!("Compare with {name}"));
    press(&mut h, Key::Enter);
    assert_eq!(active(h.state()), Some(other));
    press(&mut h, Key::Escape);
    assert_eq!(active(h.state()), None);
    assert_eq!(h.state().develop.working_version, current);
    assert_eq!(h.state().session.module(), Module::Develop);
}

#[test]
fn version_lanes_render_their_own_edits_and_only_align_in_overlay_and_wipe() {
    use crate::edit_fidelity_fixture as fixture;
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let path = fixture::photo(dir.path());
    let (mut app, photo) = crate::smoke_helpers::app_with_asset_path(&path);
    app.session.enter_module(Module::Develop);
    let first = app.develop.working_version.unwrap();
    let a = fixture::first_version();
    let mut b = fixture::second_version();
    b.crop = Some(rpe_core::Crop {
        x: 0.2,
        y: 0.25,
        width: 0.5,
        height: 0.5,
        angle: 0.,
    });
    app.session.catalog.update_develop(photo, &a).unwrap();
    let selected = app.session.catalog.create_develop_version(photo).unwrap();
    app.session.catalog.update_develop(photo, &b).unwrap();
    let edited = app.session.catalog.active_develop_version(photo).unwrap();
    let a = app.session.catalog.primary_version(photo).unwrap().develop;
    let mut b = edited.develop.clone();
    app.finish_version_change(photo, edited);
    assert!(open(&mut app, first));
    let ctx = egui::Context::default();
    crate::v2::enable(&ctx, true);
    let mut last = None;
    for shell in [
        ComparisonShell::Split,
        ComparisonShell::Wipe,
        ComparisonShell::Single,
        ComparisonShell::Single,
    ] {
        app.set_comparison_shell(shell);
        if last == Some(ComparisonShell::Single) {
            app.develop.working_mut().exposure += 0.75;
            b.exposure += 0.75;
        }
        let reference = super::reference(&app).unwrap();
        let mut expected = a.clone();
        if shell != ComparisonShell::Split {
            expected.crop = b.crop;
            expected.orientation = b.orientation;
        }
        assert_eq!(reference.settings, expected);
        let rows = rows(&app).unwrap();
        assert!(reference.labels[0].starts_with(&rows[0].name));
        assert_eq!(
            reference.labels[0] != rows[0].name,
            shell != ComparisonShell::Split
        );
        assert_eq!(reference.labels[1], rows[1].name);
        let start = Instant::now();
        loop {
            let _ = ctx.run_ui(Default::default(), |ui| {
                app.photo_surface(ui, &ctx, photo, true)
            });
            let lanes = [
                app.preview_state.before_preview(),
                app.preview_state.preview(),
            ];
            if lanes.iter().all(|lane| {
                !lane.is_rendering()
                    && crate::develop_preview::native::comparison_texture(lane).is_some()
            }) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "preview timeout {:?}",
                lanes.map(|lane| lane.error())
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        for (lane, id, recipe) in [
            (app.preview_state.before_preview(), first, &expected),
            (app.preview_state.preview(), selected.id, &b),
        ] {
            let (w, h, rgba) = lane.rgba_for(photo, id, &path).expect("missing version");
            let full = fixture::reference(&path, recipe);
            fixture::assert_shows(
                (w, h),
                rgba,
                (full.width as usize, full.height as usize),
                &full,
                fixture::FULL,
            );
        }
        last = Some(shell);
    }
    assert_eq!(
        app.session.catalog.primary_version(photo).unwrap().develop,
        a
    );
}
