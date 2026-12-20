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
