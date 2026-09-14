use std::fs;

use chrono::{TimeZone, Utc};
use rpe_intake::{
    write_panic_capture, AppInfo, Architecture, Consent, PanicCapture, PanicRecoveryPolicy,
    PanicRecoveryStore, PanicReport, PanicStoreError, Payload, Platform, Submission, SubmissionId,
    UtcTimestamp,
};

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 11, 12, 0, 0).unwrap()
}

fn capture() -> PanicCapture {
    PanicCapture::new(
        now(),
        AppInfo {
            version: "0.2.0".into(),
            build_sha: "0123456789abcdef0123456789abcdef01234567".into(),
        },
        Platform::Windows,
        Architecture::X86_64,
        "controlled panic",
        "crates/rpe-gui/src/lib.rs:123",
        "private backtrace",
    )
}

fn submission(id: SubmissionId) -> Submission {
    Submission::new(
        id,
        UtcTimestamp::from_datetime(now()),
        capture().app,
        Platform::Windows,
        Architecture::X86_64,
        Consent {
            disclosure_version: "1".into(),
            actioned_at: UtcTimestamp::from_datetime(now()),
            report_content: true,
            diagnostic_attachment: false,
        },
        Payload::PanicReport(PanicReport {
            summary: "RawPhotoEditor panic".into(),
            panic_message: "controlled panic".into(),
            backtrace_attached: false,
        }),
        Vec::new(),
    )
}

#[test]
fn capture_is_bounded_and_discovered() {
    let temp = tempfile::tempdir().unwrap();
    let store = PanicRecoveryStore::new(temp.path(), PanicRecoveryPolicy::default());
    let mut large = "x".repeat(9 * 1024);
    large.push('é');
    let bounded = PanicCapture::new(
        now(),
        capture().app,
        Platform::Windows,
        Architecture::X86_64,
        &large,
        "location",
        &"b".repeat(100 * 1024),
    );
    let path = write_panic_capture(store.logs_dir(), &bounded).unwrap();

    let snapshot = store.recover(now()).unwrap();
    assert_eq!(snapshot.pending.len(), 1);
    let recovered = snapshot.pending[0].capture.as_ref().unwrap();
    assert!(recovered.panic_message.len() <= 8 * 1024);
    assert!(recovered.backtrace.len() <= 96 * 1024);
    assert_eq!(
        snapshot.pending[0].file_name,
        path.file_name().unwrap().to_str().unwrap()
    );
}

#[test]
fn malformed_and_partial_logs_are_safe_review_items() {
    let temp = tempfile::tempdir().unwrap();
    let store = PanicRecoveryStore::new(temp.path(), PanicRecoveryPolicy::default());
    fs::create_dir_all(store.logs_dir()).unwrap();
    fs::write(store.logs_dir().join("panic-malformed.json"), b"{not json").unwrap();
    fs::write(
        store.logs_dir().join("panic-legacy.log"),
        b"panic at old.rs:7: legacy panic",
    )
    .unwrap();
    let mut unsupported = capture();
    unsupported.capture_version = 99;
    fs::write(
        store.logs_dir().join("panic-partial.json"),
        serde_json::to_vec(&unsupported).unwrap(),
    )
    .unwrap();

    let snapshot = store.recover(now()).unwrap();
    assert_eq!(snapshot.pending.len(), 3);
    assert!(snapshot.pending.iter().all(|log| log.capture.is_none()));
    assert!(snapshot.pending.iter().all(|log| log.problem.is_some()));
}

#[test]
fn queued_request_suppresses_the_prompt_and_survives_restart_exactly() {
    let temp = tempfile::tempdir().unwrap();
    let store = PanicRecoveryStore::new(temp.path(), PanicRecoveryPolicy::default());
    let path = write_panic_capture(store.logs_dir(), &capture()).unwrap();
    let source = path.file_name().unwrap().to_str().unwrap();
    let original = submission(SubmissionId::new());
    store.persist_queued(source, &original, now()).unwrap();

    let recovered = PanicRecoveryStore::new(temp.path(), PanicRecoveryPolicy::default())
        .recover(now())
        .unwrap();
    assert!(recovered.pending.is_empty());
    assert_eq!(recovered.queued.len(), 1);
    assert_eq!(recovered.queued[0].source_file, source);
    assert_eq!(recovered.queued[0].submission, original);
}

#[test]
fn receipt_dismiss_and_delete_stop_rediscovery() {
    let temp = tempfile::tempdir().unwrap();
    let store = PanicRecoveryStore::new(temp.path(), PanicRecoveryPolicy::default());

    let sent_path = write_panic_capture(store.logs_dir(), &capture()).unwrap();
    let sent_source = sent_path.file_name().unwrap().to_str().unwrap();
    let sent = submission(SubmissionId::new());
    store.persist_queued(sent_source, &sent, now()).unwrap();
    store
        .mark_delivered(sent_source, sent.submission_id)
        .unwrap();

    let dismissed_path = write_panic_capture(store.logs_dir(), &capture()).unwrap();
    let dismissed_source = dismissed_path.file_name().unwrap().to_str().unwrap();
    store.dismiss(dismissed_source).unwrap();

    let deleted_path = write_panic_capture(store.logs_dir(), &capture()).unwrap();
    let deleted_source = deleted_path.file_name().unwrap().to_str().unwrap();
    store.delete(deleted_source).unwrap();

    let snapshot = store.recover(now()).unwrap();
    assert!(snapshot.pending.is_empty());
    assert!(snapshot.queued.is_empty());
    assert!(sent_path.with_extension("sent").exists());
    assert!(dismissed_path.with_extension("dismissed").exists());
    assert!(!deleted_path.exists());
}

#[test]
fn retention_removes_oldest_logs_by_count() {
    let temp = tempfile::tempdir().unwrap();
    let policy = PanicRecoveryPolicy {
        max_log_files: 2,
        max_log_bytes: 1024 * 1024,
        max_single_log_bytes: 128 * 1024,
    };
    let store = PanicRecoveryStore::new(temp.path(), policy);
    fs::create_dir_all(store.logs_dir()).unwrap();
    for name in ["panic-1.json", "panic-2.json", "panic-3.json"] {
        fs::write(
            store.logs_dir().join(name),
            serde_json::to_vec(&capture()).unwrap(),
        )
        .unwrap();
    }

    let snapshot = store.recover(now()).unwrap();
    assert_eq!(snapshot.pruned_logs, 1);
    assert_eq!(snapshot.pending.len(), 2);
    assert!(!store.logs_dir().join("panic-1.json").exists());
}

#[test]
fn delivery_queue_uses_the_same_bounded_storage_policy() {
    let temp = tempfile::tempdir().unwrap();
    let policy = PanicRecoveryPolicy {
        max_log_files: 1,
        max_log_bytes: 1024 * 1024,
        max_single_log_bytes: 128 * 1024,
    };
    let store = PanicRecoveryStore::new(temp.path(), policy);
    let first_path = write_panic_capture(store.logs_dir(), &capture()).unwrap();
    let first_source = first_path.file_name().unwrap().to_str().unwrap();
    store
        .persist_queued(first_source, &submission(SubmissionId::new()), now())
        .unwrap();
    let second_path = write_panic_capture(store.logs_dir(), &capture()).unwrap();
    let second_source = second_path.file_name().unwrap().to_str().unwrap();
    assert!(matches!(
        store.persist_queued(second_source, &submission(SubmissionId::new()), now()),
        Err(PanicStoreError::QueueLimit)
    ));
}
