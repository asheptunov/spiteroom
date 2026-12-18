//! Headless interaction coverage for next-launch panic review and send.

use chrono::{TimeZone, Utc};
use egui_kittest::kittest::Queryable as _;
use rpe_intake::{AppInfo, Architecture, PanicCapture, PanicLog, Platform};

use crate::panic_recovery::PanicRecoveryFlow;
use crate::panic_worker::Command;

fn pending() -> PanicLog {
    PanicLog {
        file_name: "panic-test.json".into(),
        capture: Some(PanicCapture::new(
            Utc.with_ymd_and_hms(2026, 9, 11, 12, 0, 0).unwrap(),
            AppInfo {
                version: "0.2.0".into(),
                build_sha: "0123456789abcdef0123456789abcdef01234567".into(),
            },
            Platform::Windows,
            Architecture::X86_64,
            "panic while opening C:\\Users\\alex\\secret.raw",
            "C:\\Users\\alex\\source.rs:42",
            "backtrace must stay local",
        )),
        problem: None,
    }
}

fn harness(
    pending: Vec<PanicLog>,
) -> (
    egui_kittest::Harness<'static, PanicRecoveryFlow>,
    std::sync::mpsc::Receiver<Command>,
) {
    let (flow, commands) = PanicRecoveryFlow::hand_driven(pending);
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, flow: &mut PanicRecoveryFlow| {
            let mut status = String::new();
            flow.ui(ui.ctx(), &mut status, true);
        },
        flow,
    );
    harness.set_size(egui::vec2(920.0, 760.0));
    harness.run();
    (harness, commands)
}

#[test]
fn review_then_send_records_consent_and_contains_only_reviewed_fields() {
    let (mut harness, commands) = harness(vec![pending()]);
    assert!(harness
        .query_by_label("A crash report is available. Nothing has been sent.")
        .is_some());
    harness.get_by_label("Review…").click();
    harness.run();

    harness.get_by_label("Send crash report").click();
    harness.run();

    let Command::Send {
        source_file,
        submission,
    } = commands.try_recv().unwrap()
    else {
        panic!("expected a send command");
    };
    assert_eq!(source_file, "panic-test.json");
    assert!(submission.consent.report_content);
    assert!(!submission.consent.diagnostic_attachment);
    assert!(submission.attachments.is_empty());
    let rpe_intake::Payload::PanicReport(report) = submission.payload else {
        panic!("expected panic report payload");
    };
    assert!(!report.backtrace_attached);
    assert!(!report.panic_message.contains("alex"));
    assert!(!report.panic_message.contains("secret.raw"));
    assert!(!report.panic_message.contains("backtrace must stay local"));
}

#[test]
fn dismiss_and_delete_never_create_a_submission() {
    let (mut dismiss_harness, dismiss_commands) = harness(vec![pending()]);
    dismiss_harness.get_by_label("Dismiss").click();
    dismiss_harness.run();
    assert!(matches!(
        dismiss_commands.try_recv().unwrap(),
        Command::Dismiss(source) if source == "panic-test.json"
    ));

    let (mut delete_harness, delete_commands) = harness(vec![pending()]);
    delete_harness.get_by_label("Delete").click();
    delete_harness.run();
    assert!(matches!(
        delete_commands.try_recv().unwrap(),
        Command::Delete(source) if source == "panic-test.json"
    ));
}

#[test]
fn malformed_log_can_be_reviewed_but_not_sent() {
    let (mut harness, commands) = harness(vec![PanicLog {
        file_name: "panic-broken.json".into(),
        capture: None,
        problem: Some("panic log is incomplete".into()),
    }]);
    harness.get_by_label("Review…").click();
    harness.run();
    assert!(harness
        .query_by_label("This log cannot be sent: panic log is incomplete")
        .is_some());
    harness.get_by_label("Send crash report").click();
    harness.run();
    assert!(commands.try_recv().is_err());
}
