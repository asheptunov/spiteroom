//! #433: what an update changes is readable beside its install button.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::app_with_photos;
use crate::update_check::{self, UpdateCheckOutcome};
use crate::{RpeApp, SettingsTab};
use egui::{vec2, Key};
use egui_kittest::kittest::{NodeT, Queryable};

const SHORT: &str = "Spiteroom 999.0.0\r\n\r\n### Fixed\r\n\r\n- Library: **Thumbnails** show your edits, see [the guide](https://example.invalid).\r\n";

fn long() -> String {
    let items: String = (1..=80)
        .map(|n| format!("- Develop: Change number {n}.\n"))
        .collect();
    format!("Spiteroom 999.0.0\n\n### Added\n\n{items}")
}

/// The app after a manual check that found v999.0.0 with `body` as its notes.
fn found(body: &str, preview: bool) -> App {
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0]]);
    let mut h = launch(app, preview);
    h.set_size(vec2(1000., 640.));
    deliver(h.state_mut(), Some(body));
    settle(&mut h);
    h
}

/// Finish a manual check: an update with `body`, or a failure.
fn deliver(app: &mut RpeApp, body: Option<&str>) {
    app.update_flow.state.skipped_version = None;
    let (checker, tx) = update_check::hand_driven();
    app.update_flow.checker = checker;
    let outcome = body.map_or_else(
        || UpdateCheckOutcome::Failed("couldn't reach the update server".into()),
        |body| UpdateCheckOutcome::Available {
            version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
            release: rpe_update::Release {
                tag_name: "v999.0.0".into(),
                html_url: "https://example.invalid/r".into(),
                body: body.into(),
                assets: vec![],
            },
        },
    );
    tx.send(outcome).unwrap();
    app.pump_update_check();
}

fn open_updates(h: &mut App) {
    h.state_mut().open_settings_overlay();
    h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Updates;
    settle(h);
}

fn on_screen(h: &App, label: &str) -> bool {
    let rect = h.get_by_role_and_label(Role::Button, label).rect();
    h.ctx.content_rect().contains_rect(rect)
}

fn area_text(h: &App) -> String {
    let area = h.get_by_role_and_label(Role::Document, TITLE);
    area.accesskit_node().value().unwrap_or_default()
}

#[test]
fn notes_are_readable_as_headings_and_text_in_both_interfaces() {
    for preview in UIS {
        for settings in [false, true] {
            let mut h = found(SHORT, preview);
            let at = format!("{} settings={settings}", name(preview));
            if settings {
                open_updates(&mut h);
            } else {
                // Toast starts collapsed with just the header and action buttons.
                assert!(
                    h.query_by_role_and_label(Role::Document, TITLE).is_none(),
                    "{at}"
                );
                assert!(on_screen(&h, "Install update"), "{at}");
                assert!(on_screen(&h, "View release page"), "{at}");
                click(&mut h, "Show what’s new");
            }
            h.get_by_role_and_label(Role::Heading, "Fixed");
            let item = "Library: Thumbnails show your edits, see the guide.";
            assert_eq!(area_text(&h), format!("Fixed\n{item}"), "{at}");
            assert!(h.query_by_label("Spiteroom 999.0.0").is_none(), "{at}");
            assert!(h.query_by_role(Role::Link).is_none(), "{at}");
            assert!(on_screen(&h, "Install update"), "{at}");
            if !settings {
                click(&mut h, "Hide what’s new");
                assert!(
                    h.query_by_role_and_label(Role::Document, TITLE).is_none(),
                    "{at}"
                );
            }
        }
    }
}

#[test]
fn long_notes_leave_the_actions_on_screen() {
    for preview in UIS {
        for settings in [false, true] {
            let mut h = found(&long(), preview);
            if settings {
                open_updates(&mut h);
            } else {
                click(&mut h, "Show what’s new");
            }
            let at = format!("{} settings={settings}", name(preview));
            let area = h.get_by_role_and_label(Role::Document, TITLE).rect();
            assert!(area.height() <= 220.5, "{at}: {area:?}");
            assert!(on_screen(&h, "Install update"), "{at}");
            assert!(on_screen(&h, "View release page"), "{at}");
            assert!(settings || on_screen(&h, "Dismiss update notice"), "{at}");
        }
    }
}

#[test]
fn the_keyboard_reaches_and_scrolls_the_notes() {
    for preview in UIS {
        for settings in [false, true] {
            let mut h = found(&long(), preview);
            if settings {
                open_updates(&mut h);
            } else {
                click(&mut h, "Show what’s new");
            }
            let at = format!("{} settings={settings}", name(preview));
            let photo = h.state().session.active_id();
            let mut reached = false;
            for _ in 0..200 {
                press(&mut h, Key::Tab);
                let area = h.get_by_role_and_label(Role::Document, TITLE);
                if area.accesskit_node().is_focused() {
                    reached = true;
                    break;
                }
            }
            assert!(reached, "{at}: Tab never reached the notes");
            let top = |h: &App| h.get_by_label("Develop: Change number 1.").rect().top();
            let start = top(&h);
            press(&mut h, Key::ArrowDown);
            let lower = top(&h);
            assert!(lower < start, "{at}: arrow");
            press(&mut h, Key::PageDown);
            assert!(top(&h) < lower, "{at}: page");
            press(&mut h, Key::End);
            let area = h.get_by_role_and_label(Role::Document, TITLE).rect();
            let last = h.get_by_label("Develop: Change number 80.").rect();
            assert!(
                area.expand(1.).contains_rect(last),
                "{at}: {last:?} {area:?}"
            );
            press(&mut h, Key::Home);
            assert!((top(&h) - start).abs() < 1., "{at}: home");
            assert_eq!(h.state().session.active_id(), photo, "{at}");
        }
    }
}

#[test]
fn a_release_without_notes_shows_no_box() {
    for preview in UIS {
        for body in ["", "Spiteroom 999.0.0\n"] {
            for settings in [false, true] {
                let mut h = found(body, preview);
                if settings {
                    open_updates(&mut h);
                }
                assert!(h.query_by_label(TITLE).is_none(), "{}", name(preview));
                assert!(
                    h.query_by_label("Show what’s new").is_none(),
                    "{}",
                    name(preview)
                );
                assert!(on_screen(&h, "Install update"), "{}", name(preview));
            }
        }
    }
}

#[test]
fn update_callout_stays_compact_and_single_row_in_settings() {
    let current = format!("You have v{}.", rpe_update::Version::current());
    for preview in UIS {
        let mut h = found("", preview);
        open_updates(&mut h);
        let at = name(preview);
        let install = h
            .get_by_role_and_label(Role::Button, "Install update")
            .rect();
        let release = h
            .get_by_role_and_label(Role::Button, "View release page")
            .rect();
        let headings: Vec<_> = h
            .get_all_by_label("Update available: v999.0.0")
            .map(|n| n.rect())
            .collect();
        assert!(h.query_by_label(current.as_str()).is_none(), "{at}");
        assert!(
            headings
                .iter()
                .any(|heading| (heading.center().y - install.center().y).abs() < 12.0),
            "{at}: expected a heading {headings:?} sharing one row with install {install:?}"
        );
        assert!(
            install.right() < release.left(),
            "{at}: install {install:?} should sit left of release {release:?}"
        );
        // Check now sits directly beside the last-checked status, not pushed to the far right edge.
        let status = h
            .query_by_label("No recent check")
            .or_else(|| h.query_by_label("Last checked <1m ago"))
            .expect("last-checked status")
            .rect();
        let refresh = h.get_by_role_and_label(Role::Button, "Check now").rect();
        assert!(
            (refresh.left() - status.right()).abs() < 40.0,
            "{at}: Check now {refresh:?} should sit next to status {status:?}"
        );
    }
}

#[test]
fn new_ui_update_toast_clears_header_and_stands_down_over_settings() {
    let mut h = found("", true);
    let toast = h
        .ctx
        .memory(|m| m.area_rect(egui::Id::new("update_toast")))
        .expect("update_toast area");
    assert!(
        toast.top() >= 73.0,
        "New UI toast should sit below the top header bar: {toast:?}"
    );
    assert!(on_screen(&h, "Install update"));
    assert!(on_screen(&h, "View release page"));
    assert!(on_screen(&h, "Dismiss update notice"));

    // New UI Settings is full-window modal, so the toast stands down on any tab.
    h.state_mut().open_settings_overlay();
    h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Interface;
    settle(&mut h);
    assert!(h.query_by_label("Update available: v999.0.0").is_none());
}

#[test]
fn update_checking_and_download_states_render_cleanly_in_both_interfaces() {
    for preview in UIS {
        let mut h = found("", preview);
        open_updates(&mut h);
        let at = name(preview);

        // Checking for updates shows an inline status while disabling re-check.
        let (checker, _check_tx) = crate::update_check::hand_driven();
        h.state_mut().update_flow.checker = checker;
        h.run_steps(2);
        assert!(h.query_by_label("Checking for updates…").is_some(), "{at}");
        h.state_mut().update_flow.checker = crate::update_check::UpdateChecker::default();

        // Preparing (before Content-Length bytes arrive).
        let (installer, _tx) = crate::update_install::hand_driven_with_progress(None);
        h.state_mut().update_flow.installer = installer;
        h.run_steps(2);
        assert!(h.query_by_label("Preparing update…").is_some(), "{at}");

        // Determinate download renders formatted MB + percent alongside a progress bar.
        let (installer, _tx) =
            crate::update_install::hand_driven_with_progress(Some(rpe_update::Progress {
                downloaded: 12_400_000,
                total: Some(28_600_000),
            }));
        h.state_mut().update_flow.installer = installer;
        h.run_steps(2);
        assert!(h.query_by_label("Downloading update…").is_some(), "{at}");
        assert!(h.query_by_label("12.4 / 28.6 MB · 43%").is_some(), "{at}");
        assert!(
            h.query_by_role(Role::ProgressIndicator).is_some(),
            "{at}: expected determinate ProgressBar"
        );

        // Completed bytes waiting on SHA-256 verification.
        let (installer, _tx) =
            crate::update_install::hand_driven_with_progress(Some(rpe_update::Progress {
                downloaded: 28_600_000,
                total: Some(28_600_000),
            }));
        h.state_mut().update_flow.installer = installer;
        h.run_steps(2);
        assert!(h.query_by_label("Verifying update…").is_some(), "{at}");

        // Chunked transfer with unknown total size.
        let (installer, _tx) =
            crate::update_install::hand_driven_with_progress(Some(rpe_update::Progress {
                downloaded: 5_200_000,
                total: None,
            }));
        h.state_mut().update_flow.installer = installer;
        h.run_steps(2);
        assert!(
            h.query_by_label("Downloading update… (5.2 MB)").is_some(),
            "{at}"
        );
    }
}
