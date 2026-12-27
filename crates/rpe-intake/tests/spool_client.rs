use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};
use rpe_intake::{
    canonical_request_sha256, BackoffPolicy, Clock, DeliveryOutcome, JitterSource,
    QueueEntryStatus, Receipt, ReceiptStatus, RouteClass, SpoolError, SpoolPolicy, SpoolStore,
    Submission, SubmissionClient, SubmissionTransport, TransportError,
};
use serde_json::Value;

fn fixture() -> Vec<u8> {
    fs::read(format!(
        "{}/contract/fixtures/v1/valid/v1-feature_request-minimal-valid.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn now() -> DateTime<Utc> {
    "2026-01-02T03:04:05Z".parse().unwrap()
}

fn submission() -> Submission {
    Submission::from_json(&fixture(), now()).unwrap()
}

#[derive(Clone)]
struct TestClock(Arc<Mutex<DateTime<Utc>>>);

impl TestClock {
    fn new(value: DateTime<Utc>) -> Self {
        Self(Arc::new(Mutex::new(value)))
    }

    fn advance(&self, duration: Duration) {
        let mut value = self.0.lock().unwrap();
        *value += duration;
    }
}

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

struct FixedJitter(u64);

impl JitterSource for FixedJitter {
    fn next_u64(&mut self) -> u64 {
        self.0
    }
}

#[derive(Clone)]
struct ScriptedTransport {
    state: Arc<Mutex<TransportState>>,
}

struct TransportState {
    outcomes: VecDeque<ScriptedOutcome>,
    bodies: Vec<Vec<u8>>,
}

enum ScriptedOutcome {
    Network,
    Receipt(ReceiptStatus),
    Http(u16),
}

impl ScriptedTransport {
    fn new(outcomes: impl IntoIterator<Item = ScriptedOutcome>) -> Self {
        Self {
            state: Arc::new(Mutex::new(TransportState {
                outcomes: outcomes.into_iter().collect(),
                bodies: Vec::new(),
            })),
        }
    }

    fn bodies(&self) -> Vec<Vec<u8>> {
        self.state.lock().unwrap().bodies.clone()
    }
}

impl SubmissionTransport for ScriptedTransport {
    fn submit(&self, _route: RouteClass, request_body: &[u8]) -> Result<Receipt, TransportError> {
        let mut state = self.state.lock().unwrap();
        state.bodies.push(request_body.to_vec());
        match state.outcomes.pop_front().unwrap() {
            ScriptedOutcome::Network => Err(TransportError::Network("offline".into())),
            ScriptedOutcome::Http(status) => Err(TransportError::Http {
                status,
                error: None,
            }),
            ScriptedOutcome::Receipt(status) => {
                let submission: Submission =
                    Submission::from_json(request_body, now() + Duration::days(1)).unwrap();
                Ok(Receipt {
                    schema_version: "1".into(),
                    receipt_id: "01890f4c-7c00-7000-8000-000000000001".into(),
                    submission_id: submission.submission_id,
                    received_at: rpe_intake::UtcTimestamp::new("2026-01-02T03:04:06Z").unwrap(),
                    canonical_request_sha256: canonical_request_sha256(request_body).unwrap(),
                    status,
                })
            }
        }
    }
}

fn client(
    store: SpoolStore,
    transport: ScriptedTransport,
    clock: TestClock,
) -> SubmissionClient<ScriptedTransport, TestClock, FixedJitter> {
    SubmissionClient::new(
        store,
        transport,
        clock,
        FixedJitter(0),
        BackoffPolicy {
            initial: StdDuration::from_secs(4),
            maximum: StdDuration::from_secs(60),
        },
    )
}

#[test]
fn restart_retry_preserves_exact_id_and_request_bytes_until_duplicate_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let store = SpoolStore::new(temp.path(), SpoolPolicy::default());
    let clock = TestClock::new(now());
    let transport = ScriptedTransport::new([
        ScriptedOutcome::Network,
        ScriptedOutcome::Receipt(ReceiptStatus::Duplicate),
    ]);
    let expected = submission();

    let mut first = client(store.clone(), transport.clone(), clock.clone());
    assert_eq!(first.enqueue(&expected).unwrap(), expected.submission_id);
    let outcome = first.attempt(expected.submission_id).unwrap();
    let DeliveryOutcome::RetryScheduled {
        attempts,
        next_attempt_at,
        ..
    } = outcome
    else {
        panic!("expected retry")
    };
    assert_eq!(attempts, 1);
    assert_eq!(next_attempt_at, now() + Duration::seconds(3));
    drop(first);

    clock.advance(Duration::seconds(3));
    let mut restarted = client(store, transport.clone(), clock);
    let outcome = restarted.attempt(expected.submission_id).unwrap();
    assert!(matches!(
        outcome,
        DeliveryOutcome::Delivered(Receipt {
            status: ReceiptStatus::Duplicate,
            ..
        })
    ));
    let bodies = transport.bodies();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
    let replayed: Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(
        replayed["submission_id"],
        expected.submission_id.to_string()
    );
    assert!(restarted.queue_state().unwrap().entries.is_empty());
}

#[test]
fn permanent_failure_stays_visible_until_user_retry_or_delete() {
    let temp = tempfile::tempdir().unwrap();
    let store = SpoolStore::new(temp.path(), SpoolPolicy::default());
    let clock = TestClock::new(now());
    let transport = ScriptedTransport::new([
        ScriptedOutcome::Http(400),
        ScriptedOutcome::Receipt(ReceiptStatus::Accepted),
    ]);
    let value = submission();
    let mut client = client(store, transport, clock);
    client.enqueue(&value).unwrap();

    assert!(matches!(
        client.attempt(value.submission_id).unwrap(),
        DeliveryOutcome::PermanentlyFailed { .. }
    ));
    let state = client.queue_state().unwrap();
    assert!(matches!(
        state.entries[0].status,
        QueueEntryStatus::PermanentlyFailed { .. }
    ));
    assert!(client.process_due().unwrap().is_empty());

    client.retry_now(value.submission_id).unwrap();
    assert!(matches!(
        client.attempt(value.submission_id).unwrap(),
        DeliveryOutcome::Delivered(_)
    ));
    assert!(!client.delete(value.submission_id).unwrap());
}

#[test]
fn corrupt_entries_are_reported_and_only_safe_names_can_be_deleted() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("corrupt.json"), b"not json").unwrap();
    let store = SpoolStore::new(temp.path(), SpoolPolicy::default());
    let state = store.recover(now()).unwrap();
    assert_eq!(state.corrupt.len(), 1);
    assert_eq!(state.corrupt[0].file_name, "corrupt.json");
    assert!(matches!(
        store.delete_corrupt("../corrupt.json"),
        Err(SpoolError::UnsafeFileName)
    ));
    assert!(store.delete_corrupt("corrupt.json").unwrap());
}

#[test]
fn spool_enforces_item_bound_and_expires_stale_entries() {
    let temp = tempfile::tempdir().unwrap();
    let policy = SpoolPolicy {
        max_items: 1,
        max_disk_bytes: 4 * 1024 * 1024,
        max_age: Duration::seconds(10),
    };
    let store = SpoolStore::new(temp.path(), policy);
    let first = submission();
    store.enqueue(&first, now()).unwrap();

    let mut value: Value = serde_json::from_slice(&fixture()).unwrap();
    value["submission_id"] = Value::String("20000000-0000-4000-8000-000000000099".into());
    let second = Submission::from_json(&serde_json::to_vec(&value).unwrap(), now()).unwrap();
    assert!(matches!(
        store.enqueue(&second, now()),
        Err(SpoolError::ItemLimit(1))
    ));

    let state = store.recover(now() + Duration::seconds(10)).unwrap();
    assert_eq!(state.expired, vec![first.submission_id]);
    assert!(state.entries.is_empty());
}

#[test]
fn same_id_and_body_is_idempotent_but_same_id_with_other_body_is_a_collision() {
    let temp = tempfile::tempdir().unwrap();
    let store = SpoolStore::new(temp.path(), SpoolPolicy::default());
    let first = submission();
    store.enqueue(&first, now()).unwrap();
    store.enqueue(&first, now()).unwrap();

    let mut changed = first.clone();
    if let rpe_intake::Payload::FeatureRequest(payload) = &mut changed.payload {
        payload.description.push('!');
    }
    assert!(matches!(
        store.enqueue(&changed, now()),
        Err(SpoolError::IdCollision)
    ));
}

#[test]
fn backoff_is_exponential_capped_and_deterministic_with_injected_jitter() {
    let policy = BackoffPolicy {
        initial: StdDuration::from_secs(4),
        maximum: StdDuration::from_secs(10),
    };
    assert_eq!(policy.delay(1, 0), StdDuration::from_secs(3));
    assert_eq!(policy.delay(2, 0), StdDuration::from_secs(6));
    assert_eq!(policy.delay(3, 0), StdDuration::from_millis(7_500));
    assert_eq!(policy.delay(30, 0), StdDuration::from_millis(7_500));
}

#[test]
fn queued_record_bytes_are_bounded_including_persistence_overhead() {
    let temp = tempfile::tempdir().unwrap();
    let request_len = submission().to_json_bytes(now()).unwrap().len() as u64;
    let store = SpoolStore::new(
        temp.path(),
        SpoolPolicy {
            max_items: 2,
            max_disk_bytes: request_len,
            max_age: Duration::days(1),
        },
    );
    assert!(matches!(
        store.enqueue(&submission(), now()),
        Err(SpoolError::ByteLimit(_))
    ));
}

#[test]
fn a_queued_submission_can_be_read_back_until_it_is_deleted() {
    let temp = tempfile::tempdir().unwrap();
    let store = SpoolStore::new(temp.path(), SpoolPolicy::default());
    let sent = submission();
    let id = store.enqueue(&sent, now()).unwrap();
    assert_eq!(store.submission(id, now()).unwrap(), Some(sent));
    store.delete(id).unwrap();
    assert_eq!(store.submission(id, now()).unwrap(), None);
}

#[test]
fn a_report_queued_by_an_older_version_still_loads_and_sends() {
    let temp = tempfile::tempdir().unwrap();
    let body = String::from_utf8(submission().to_json_bytes(now()).unwrap()).unwrap();
    let id = submission().submission_id;
    let record = serde_json::json!({
        "record_version": 1, "generation": 0, "submission_id": id.to_string(),
        "route_class": "general", "request_body": body,
        "enqueued_at": "2026-01-02T03:04:05Z", "expires_at": "2026-02-01T03:04:05Z",
        "attempts": 0, "next_attempt_at": "2026-01-02T03:04:05Z",
        "status": {"state": "pending"}
    });
    fs::write(
        temp.path().join(format!("{id}.00000000000000000000.json")),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let transport = ScriptedTransport::new([ScriptedOutcome::Receipt(ReceiptStatus::Accepted)]);
    let mut client = client(
        SpoolStore::new(temp.path(), SpoolPolicy::default()),
        transport.clone(),
        TestClock::new(now()),
    );
    assert!(matches!(
        client.process_due().unwrap()[..],
        [DeliveryOutcome::Delivered(_)]
    ));
    assert_eq!(transport.bodies(), [body.into_bytes()]);
}
