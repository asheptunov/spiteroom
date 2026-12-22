use super::*;
use crate::{catalog_flow::CatalogRequest, v2, Catalog, RecoveryScreen, RpeApp, RpeAppState};
use egui_kittest::{kittest::Queryable, Harness};
use rpe_update::{Release, UpdateError};

struct Mock(Option<&'static str>);
impl ReleaseFeed for Mock {
    fn latest(&self, _: rpe_update::Channel) -> rpe_update::Result<Release> {
        self.0
            .map(rpe_update::test_support::sample_release)
            .ok_or_else(|| UpdateError::Offline("offline".into()))
    }
}

fn future(path: &Path) {
    drop(Catalog::open(path).unwrap());
    let mut bytes = std::fs::read(path).unwrap();
    // SQLite stores user_version at byte 60 in big-endian order. Leave
    // stale metadata intact to represent a future, unfamiliar writer.
    bytes[60..64].copy_from_slice(&999_i32.to_be_bytes());
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn both_interfaces_keep_the_current_catalog_and_offer_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.rpedb");
    future(&path);
    let old = std::fs::read(&path).unwrap();
    for preview in [false, true] {
        let screen = RecoveryScreen::new(path.clone(), "cannot open".into());
        let mut h = Harness::new_ui_state(
            move |ui, screen: &mut RecoveryScreen| {
                if preview != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), preview);
                }
                screen.ui(ui);
            },
            screen,
        );
        h.run_steps(4);
        h.get_by_label("Check for updates");
        h.get_by_label("Open another catalog…");
        h.get_by_label("New catalog…");
        assert!(h.query_by_label("Retry").is_none());
        assert!(h.query_by_label("Open a copy").is_none());
        h.get_by_label("Backups").click();
        h.run_steps(6);
        h.get_by_label("Open a copy");
        h.key_press(egui::Key::Escape);
        h.run_steps(6);
        h.get_by_label("Check for updates");
        h.get_by_label("Close").click();
        h.run_steps(6);
        h.get_by_label("Open catalog…");
        h.get_by_label("Recovery options").click();
        h.run_steps(6);
        h.get_by_label("Check for updates");
        let mut app = RpeApp::new_with_settings_path(Catalog::open_in_memory().unwrap(), None);
        app.catalog_flow.request = Some(CatalogRequest::Open(path.clone()));
        app.catalog_flow.approved = true;
        let mut state = RpeAppState::Open(Box::new(app));
        crate::catalog_lifecycle::process_request(&mut state);
        let RpeAppState::Open(app) = state else {
            panic!("lost active catalog")
        };
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                if preview != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), preview);
                }
                app.catalog_transition_ui(ui.ctx());
            },
            *app,
        );
        h.run_steps(3);
        h.get_by_label("Check for updates");
        assert!(h.query_by_label("New catalog…").is_none());
        assert!(h.query_by_label("Backups").is_none());
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(h.state().catalog_flow.upgrade.is_none());
        assert!(h.state().session.catalog.path().is_none());
        assert_eq!(std::fs::read(&path).unwrap(), old);
    }
}

#[test]
fn both_interfaces_check_a_mock_feed_against_the_required_version() {
    for preview in [false, true] {
        for (tag, minimum, expected) in [
            (Some("v999.0.0"), Some("998.0.0"), "View release"),
            (
                Some("v997.0.0"),
                Some("998.0.0"),
                "The latest release, 997.0.0, is still too old for this catalog.",
            ),
            (
                Some("v0.1.0"),
                None,
                "No newer public release was found. Try the application version that this catalog was last saved with.",
            ),
            (
                None,
                None,
                "Couldn’t check for updates. Check your connection and try again.",
            ),
            (
                Some("v999.0.0"),
                None,
                "Spiteroom 999.0.0 is available. Check the release notes for compatibility.",
            ),
        ] {
            let notice = Notice {
                info: Requirement {
                    schema: 999,
                    minimum: minimum.map(String::from),
                    writer: Some("998.0.1".into()),
                    commit: None,
                    kind: Some("development".into()),
                },
                checker: UpdateChecker::default(),
                result: None,
                error: None,
                feed_base_url: None,
            };
            let mut h = Harness::new_ui_state(
                move |ui, n: &mut Notice| {
                    if preview != v2::enabled(ui.ctx()) {
                        v2::enable(ui.ctx(), preview);
                    }
                    n.content(ui, true, || Mock(tag));
                },
                notice,
            );
            h.run_steps(3);
            h.get_by_label(&h.state().message());
            h.get_by_label("Check for updates").click();
            for _ in 0..100 {
                h.step();
                if h.state().result.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            h.run_steps(2);
            h.get_by_label(expected);
        }
    }
}

#[test]
fn recovered_copy_preserves_both_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.rpedb");
    future(&path);
    let old = std::fs::read(&path).unwrap();
    let source = dir.path().join("backup.rpedb");
    drop(Catalog::open(&source).unwrap());
    let backup = std::fs::read(&source).unwrap();
    assert!(crate::recovery_screen::open_copy(&path, &path).is_err());
    let copy = crate::recovery_screen::open_copy(&path, &source).unwrap();
    assert_ne!(copy.path().unwrap(), path);
    assert_ne!(copy.path().unwrap(), source);
    assert_eq!(std::fs::read(path).unwrap(), old);
    assert_eq!(std::fs::read(source).unwrap(), backup);
}

#[test]
fn one_explanation_per_catalog() {
    let mut n = Notice {
        info: Requirement {
            schema: 999,
            minimum: Some("999.0.0".into()),
            writer: Some("999.1.1".into()),
            commit: Some("abcd1234567".into()),
            kind: Some("official".into()),
        },
        checker: UpdateChecker::default(),
        result: None,
        error: None,
        feed_base_url: None,
    };
    let text = n.message();
    assert!(text.contains("999.0.0") && text.contains(&Version::current().to_string()));
    assert!(!text.contains("abcd123"));
    n.info.minimum = None;
    n.info.kind = Some("development".into());
    let text = n.message();
    assert!(text.contains("abcd123") && text.contains("catalog owner"));
    n.info.commit = None;
    assert!(n.message().contains("a development build"));
    n.info.kind = None;
    assert!(n.message().contains("newer version"));
}

const GUIDANCE: &str = "This catalog was saved with development build abc1234. Open it with that build or a newer one. If you don’t have access, contact the catalog owner.";

/// Stands in for metadata written by a newer developer build; reading that
/// metadata from disk is covered in `rpe-catalog`.
fn from_development_build(notice: &mut Notice) {
    notice.info.kind = Some("development".into());
    notice.info.commit = Some("abc1234567".into());
}

/// The startup screen and the in-app switch dialog, in both interfaces, each
/// holding a developer catalog and pointed at `feed`. `drive` uses each one.
fn both_surfaces(feed: impl Fn() -> String, drive: impl Fn(&mut dyn FnMut(Step) -> bool, bool)) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.rpedb");
    future(&path);
    let old = std::fs::read(&path).unwrap();
    for preview in [false, true] {
        let mut screen = RecoveryScreen::new(path.clone(), "cannot open".into());
        let notice = screen.upgrade.as_mut().unwrap();
        from_development_build(notice);
        notice.feed_base_url = Some(feed());
        let mut h = Harness::new_ui_state(
            move |ui, screen: &mut RecoveryScreen| {
                if preview != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), preview);
                }
                screen.ui(ui);
            },
            screen,
        );
        h.run_steps(4);
        drive(&mut |step| apply(&mut h, step), true);

        let mut app = RpeApp::new_with_settings_path(Catalog::open_in_memory().unwrap(), None);
        app.catalog_flow.request = Some(CatalogRequest::Open(path.clone()));
        app.catalog_flow.approved = true;
        let mut state = RpeAppState::Open(Box::new(app));
        crate::catalog_lifecycle::process_request(&mut state);
        let RpeAppState::Open(mut app) = state else {
            panic!("lost active catalog")
        };
        let notice = app.catalog_flow.upgrade.as_mut().unwrap();
        from_development_build(notice);
        notice.feed_base_url = Some(feed());
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                if preview != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), preview);
                }
                app.catalog_transition_ui(ui.ctx());
            },
            *app,
        );
        h.run_steps(3);
        drive(&mut |step| apply(&mut h, step), false);
        assert!(h.state().session.catalog.path().is_none(), "catalog kept");
        assert_eq!(std::fs::read(&path).unwrap(), old);
    }
}

enum Step<'a> {
    Click(&'a str),
    Shows(&'a str),
}

fn apply<S>(h: &mut Harness<'_, S>, step: Step) -> bool {
    match step {
        Step::Click(label) => {
            h.get_by_label(label).click();
            // A busy spinner repaints forever, so advance a fixed count.
            h.run_steps(3);
            true
        }
        Step::Shows(label) => {
            h.step();
            h.query_by_label(label).is_some()
        }
    }
}

#[test]
fn a_mock_update_response_keeps_developer_guidance_on_both_surfaces() {
    let response: &'static str = Box::leak(
        rpe_update::test_support::http_ok_json(
            r#"{"tag_name":"v999.0.0","html_url":"https://example.invalid/r","body":"","draft":false,"prerelease":false,"assets":[]}"#,
        )
        .into_boxed_str(),
    );
    let feed = || rpe_update::test_support::serve_once(response);
    both_surfaces(feed, |ui, _| {
        assert!(ui(Step::Shows(GUIDANCE)));
        ui(Step::Click("Check for updates"));
        let result = "Spiteroom 999.0.0 is available. Check the release notes for compatibility.";
        // The mock server answers on its own thread.
        let answered = (0..2000).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(2));
            ui(Step::Shows(result))
        });
        assert!(answered);
        assert!(ui(Step::Shows("View release")));
        assert!(ui(Step::Shows(GUIDANCE)));
    });
}

#[test]
fn cancel_and_close_leave_a_check_in_flight_on_both_surfaces() {
    // Listens but never answers, so the check stays busy. Dropping the
    // listeners at the end of the test releases the worker threads.
    let listeners = std::cell::RefCell::new(Vec::new());
    let feed = || {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listeners.borrow_mut().push(listener);
        url
    };
    for dismiss in ["Cancel", "Close"] {
        both_surfaces(feed, |ui, startup| {
            ui(Step::Click("Check for updates"));
            assert!(ui(Step::Shows("Checking for updates…")));
            assert_eq!(ui(Step::Shows("Cancel")), !startup);
            if startup {
                // Startup has no catalog to go back to, so only Close applies.
                ui(Step::Click("Close"));
                assert!(ui(Step::Shows("Recovery options")));
            } else {
                ui(Step::Click(dismiss));
                assert!(!ui(Step::Shows(GUIDANCE)));
            }
        });
    }
}
