use super::*;
use egui_kittest::{kittest::Queryable, Harness};

#[test]
fn settings_back_and_sections_keep_the_underlying_photo() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(1);
    app.open_settings_overlay();
    app.overlays.settings.as_mut().unwrap().tab = SettingsTab::Interface;
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            if !v2::enabled(ui.ctx()) {
                v2::enable(ui.ctx(), true);
            }
            app.settings_overlay_ui(ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(1024., 700.));
    h.run_steps(12);
    h.get_by_label("Flash Develop clipping overlay");
    h.get_by_label("Catalog").click();
    h.run_steps(6);
    h.get_by_label("This catalog is in memory.");
    h.get_by_label("Developer").click();
    h.run_steps(6);
    h.get_by_label("Export Diagnostic Bundle…");
    h.get_by_label(crate::ui_catalog::folder());
    h.get_by_label("No crash reports.");
    h.get_by_label("Updates").click();
    h.run_steps(6);
    h.get_by_label("Check now");
    h.get_by_label("Automatically check for updates");
    h.get_by_label("Stable");
    h.get_by_label(&format!("Version {}", env!("CARGO_PKG_VERSION")));
    h.get_by_label("Back").click();
    h.run_steps(5);
    assert!(h.state().overlays.settings.is_none());
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
}

#[test]
fn review_opens_pending_report_without_sending() {
    let (recovery, commands, events) =
        crate::panic_recovery::PanicRecoveryFlow::hand_driven(vec![rpe_intake::PanicLog {
            file_name: "panic-test.json".into(),
            capture: None,
            problem: Some("Unreadable".into()),
        }]);
    let mut h = Harness::new_ui_state(
        |ui, flow: &mut crate::panic_recovery::PanicRecoveryFlow| {
            full::crash_reports(ui, flow, &mut None);
            flow.ui(ui.ctx(), &mut String::new(), false);
        },
        recovery,
    );
    h.set_size(egui::vec2(1024., 800.));
    h.run_steps(8);
    h.get_by_label("Review").click();
    h.run_steps(8);
    h.get_by_label("Send crash report");
    assert!(
        matches!(commands.try_recv().unwrap(),crate::panic_worker::Command::Dismiss(name) if name=="panic-test.json")
    );
    events
        .send(crate::panic_worker::Event::Snapshot {
            archive: vec!["panic-test.dismissed".into()],
            pending: vec![],
            queued: 0,
            corrupt_records: 0,
            pruned_logs: 0,
        })
        .unwrap();
    h.run_steps(3);
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    h.get_by_label("Mark unread");
    assert!(h.query_by_label("Working…").is_none());
    assert!(commands.try_recv().is_err());
}
