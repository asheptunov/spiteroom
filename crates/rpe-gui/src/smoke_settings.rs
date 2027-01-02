use super::smoke_helpers::*;
use super::*;
use rpe_core::DevelopSettings;
use rpe_update::test_support::{http_ok_json, serve_once};

#[test]
fn settings_opens_on_the_first_section() {
    let (app, _) = app_with_photos(1);
    let harness = settings_overlay_harness(app);
    assert!(harness.state().overlays.settings.as_ref().unwrap().tab == SettingsTab::Interface);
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
        !keymap_path.exists() && !harness.state().status.contains("bindings"),
        "unchanged key bindings are neither saved nor mentioned"
    );
}

#[test]
fn a_changed_key_binding_is_saved() {
    let config = tempfile::tempdir().unwrap();
    let path = config.path().join("keybindings.txt");
    let (mut app, _ids) = app_with_photos(1);
    app.settings_flow.keymap_path = Some(path.clone());
    app.open_settings_overlay();
    let rows = &mut app.overlays.settings.as_mut().unwrap().rows;
    let row = rows.iter_mut().find(|r| r.id == "develop.zoom-in").unwrap();
    row.chord = "F9".into();
    assert!(app.apply_settings_overlay());
    assert!(std::fs::read_to_string(&path).unwrap().contains("F9"));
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
    assert!(harness.query_by_label("Up to date").is_some());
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
        html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.0.0".into(),
        body: "Notes: something changed.".into(),
        assets: vec![rpe_update::ReleaseAsset {
            name: "Spiteroom-999.0.0-x64.msi".into(),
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
            html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.0.0".into(),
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
            html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.0.0".into(),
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

    // The notice headlines the version on one line and carries the same
    // primary action as the Updates tab, so an update never requires a detour
    // through Settings.
    assert!(harness
        .query_by_label("Update available: v999.0.0")
        .is_some());
    assert!(harness.query_by_label("Install update").is_some());
    assert!(harness.query_by_label("View release page").is_some());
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
            html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.0.0".into(),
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
            html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.1.0".into(),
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

/// An install started from the toast must keep the toast on screen even if
/// that version was dismissed: the toast is the only surface rendering the
/// download, and `pump_update_install` still hands off to the OS installer and
/// closes the app when it lands. Dismissing mid-download would otherwise make
/// the app exit into an installer the user thought they had declined.
#[test]
fn update_toast_ui_stays_up_while_an_install_is_in_flight() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, _ids) = app_with_photos(1);
    let version = rpe_update::Version::parse_tag("v999.0.0").unwrap();
    app.update_flow.last_check = Some(UpdateCheckOutcome::Available {
        version,
        release: rpe_update::Release {
            tag_name: "v999.0.0".into(),
            html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.0.0".into(),
            body: String::new(),
            assets: vec![],
        },
    });
    // Dismissed *and* downloading: the in-flight install wins.
    app.update_flow.state.skipped_version = Some(version.to_string());
    let (installer, _worker) = update_install::hand_driven();
    app.update_flow.installer = installer;
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.update_toast_ui(&ctx);
        },
        app,
    );
    // `run` refuses to settle while the download spinner keeps requesting
    // repaints — which is itself the evidence the notice stayed up.
    harness.run_steps(2);

    assert!(harness
        .query_by_label("Update available: v999.0.0")
        .is_some());
}

/// The File -> Check for updates path must raise the toast, not just the status
/// bar. It shares `start_update_check`/`pump_update_check` with the Settings
/// tab, so the outcome lands in the same `last_check` the toast reads — this
/// pins that, because the status-bar line alone looks like a working notice
/// and would hide a broken toast.
#[test]
fn a_manual_check_raises_the_toast_and_not_only_the_status_bar() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, _ids) = app_with_photos(1);
    app.update_flow.state.skipped_version = None;

    let (checker, tx) = update_check::hand_driven();
    app.update_flow.checker = checker;
    tx.send(UpdateCheckOutcome::Available {
        version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
        release: rpe_update::Release {
            tag_name: "v999.0.0".into(),
            html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.0.0".into(),
            body: String::new(),
            assets: vec![],
        },
    })
    .unwrap();
    app.pump_update_check();

    // The status bar reports it...
    assert!(app.status.contains("Update available: v999.0.0"));

    // ...and so does the toast, with its actions.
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
    assert!(harness.query_by_label("Install update").is_some());
}

/// An explicit check clears a previous dismissal, so a user who skipped a
/// version once and later asks again gets the notice back rather than a
/// status-bar line with no way to act on it. A silent auto-check must not
/// clear it — that is the nag the dismissal exists to stop.
///
/// Drives `start_update_check` with no feed reachable: the clearing happens
/// before the worker is spawned, so the check's own outcome is irrelevant
/// here. `state.save()` writes the real `update_state.json`, so this asserts
/// on the in-memory field the toast actually reads.
#[test]
fn an_explicit_check_clears_a_previous_dismissal_but_a_silent_one_does_not() {
    let (mut app, _ids) = app_with_photos(1);
    let ctx = egui::Context::default();

    app.update_flow.state.skipped_version = Some("999.0.0".into());
    app.start_update_check(&ctx, true);
    assert_eq!(
        app.update_flow.state.skipped_version.as_deref(),
        Some("999.0.0"),
        "a silent auto-check leaves the dismissal alone"
    );

    // Let the silent check finish so the `is_busy` guard doesn't swallow the
    // manual one below.
    app.update_flow.checker = update_check::UpdateChecker::default();

    app.start_update_check(&ctx, false);
    assert_eq!(
        app.update_flow.state.skipped_version, None,
        "an explicit check re-asks the question, so it clears the skip"
    );
}

/// The Settings Updates tab and the toast render the same shared installer, so
/// only one of them may be on screen at a time — otherwise a download shows two
/// spinners counting the same bytes. The tab is the more specific surface and
/// wins.
#[test]
fn update_toast_ui_stands_down_while_the_updates_tab_is_open() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, _ids) = app_with_photos(1);
    app.update_flow.state.skipped_version = None;
    app.update_flow.last_check = Some(UpdateCheckOutcome::Available {
        version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
        release: rpe_update::Release {
            tag_name: "v999.0.0".into(),
            html_url: "https://github.com/asheptunov/spiteroom/releases/tag/v999.0.0".into(),
            body: String::new(),
            assets: vec![],
        },
    });
    app.open_settings_overlay();
    app.overlays.settings.as_mut().unwrap().tab = SettingsTab::Updates;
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

    // A different tab does not suppress it — only the tab that renders the
    // same notice does.
    harness.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Keybindings;
    harness.run();
    assert!(harness
        .query_by_label("Update available: v999.0.0")
        .is_some());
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
