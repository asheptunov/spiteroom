use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};
use rpe_intake::{
    prepare_image, AppInfo, Architecture, BackoffPolicy, BugReport, Clock, Consent,
    ImageFeedbackClient, ImageLimits, ImageOutcome, ImageRole, ImageSource, ImageSpool,
    JitterSource, Payload, Platform, PreparedImage, QueueEntryStatus, SpoolError, SpoolPolicy,
    Submission, SubmissionId, UreqTransport, UtcTimestamp,
};

use crate::image_server::{Fault, Server, RECEIPT_ID, TOKEN};

const SUBMIT: &str = "POST /v2/submissions/general";
const TEXT: &str = "POST /v1/submissions/general";
const PUT: &str = "PUT attachment";
/// Matches the next image upload, for a fault.
const NEXT_PUT: &str = "PUT /v2/";

fn start() -> DateTime<Utc> {
    "2026-01-02T03:04:05Z".parse().unwrap()
}

#[derive(Clone)]
pub struct TestClock(Arc<Mutex<DateTime<Utc>>>);

impl TestClock {
    fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

pub struct NoJitter;

impl JitterSource for NoJitter {
    fn next_u64(&mut self) -> u64 {
        0
    }
}

type Client = ImageFeedbackClient<UreqTransport, TestClock, NoJitter>;

struct Fixture {
    server: Server,
    temp: tempfile::TempDir,
    clock: TestClock,
}

impl Fixture {
    fn new() -> Self {
        Self {
            server: Server::start(),
            temp: tempfile::tempdir().unwrap(),
            clock: TestClock(Arc::new(Mutex::new(start()))),
        }
    }

    fn root(&self) -> PathBuf {
        self.temp.path().join("feedback-images")
    }

    /// A new one stands for the app having been restarted.
    fn client(&self) -> Client {
        self.client_to(&self.server.endpoint)
    }

    fn client_to(&self, endpoint: &str) -> Client {
        ImageFeedbackClient::new(
            ImageSpool::new(self.root(), SpoolPolicy::default()),
            UreqTransport::new(endpoint, StdDuration::from_secs(5)).unwrap(),
            self.clock.clone(),
            NoJitter,
            BackoffPolicy::default(),
        )
    }

    /// A client with one report of two images queued.
    fn queued(&self) -> (Client, Submission) {
        let client = self.client();
        let report = report();
        client.enqueue(&report, &images()).unwrap();
        (client, report)
    }

    fn saved(&self) -> usize {
        fs::read_dir(self.root()).map_or(0, |entries| entries.count())
    }
}

fn report() -> Submission {
    let at = UtcTimestamp::from_datetime(start());
    Submission::new(
        SubmissionId::new(),
        at.clone(),
        AppInfo {
            version: "0.6.1".into(),
            build_sha: "0123456789abcdef0123456789abcdef01234567".into(),
        },
        Platform::Windows,
        Architecture::X86_64,
        Consent {
            disclosure_version: "feedback-1".into(),
            actioned_at: at,
            report_content: true,
            diagnostic_attachment: false,
        },
        Payload::BugReport(BugReport {
            title: "Synthetic".into(),
            description: "First line\r\nsecond.".into(),
            steps: None,
            expected: None,
            actual: None,
        }),
        Vec::new(),
    )
}

fn images() -> Vec<PreparedImage> {
    let pixels = |value: u8| [value, value, value, 255].repeat(64);
    let image = |value| {
        prepare_image(
            ImageSource::Rgba {
                width: 8,
                height: 8,
                pixels: &pixels(value),
            },
            &ImageLimits::BUILT_IN,
        )
        .unwrap()
    };
    let mut second = image(200);
    second.role = ImageRole::SupportingImage;
    vec![image(10), second]
}

fn delivered(id: SubmissionId, receipt: bool, sent: usize) -> ImageOutcome {
    ImageOutcome::Delivered {
        submission_id: id,
        receipt_id: receipt.then(|| RECEIPT_ID.to_string()),
        images_sent: sent,
        images_total: 2,
    }
}

fn waiting(outcome: ImageOutcome) -> (DateTime<Utc>, bool, usize) {
    match outcome {
        ImageOutcome::Waiting {
            next_attempt_at,
            text_delivered,
            images_sent,
            ..
        } => (next_attempt_at, text_delivered, images_sent),
        other => panic!("expected to wait, got {other:?}"),
    }
}

fn files_under(path: &Path) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(files_under(&path));
        } else {
            all.push(fs::read(path).unwrap());
        }
    }
    all
}

#[test]
fn the_report_goes_first_then_each_image() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    let id = report.submission_id;

    assert_eq!(client.process_due().unwrap(), [delivered(id, true, 2)]);

    assert_eq!(fixture.server.calls(), [SUBMIT, PUT, PUT]);
    let first = fixture.server.request(1);
    assert_eq!(first.headers["content-type"], "image/png");
    assert_eq!(first.headers["x-spiteroom-upload-token"], TOKEN);
    assert_eq!(first.body, images()[0].bytes);
    assert_eq!(fixture.server.request(2).body, images()[1].bytes);
    assert_eq!(fixture.saved(), 0);
}

#[test]
fn only_a_documented_answer_means_images_are_accepted() {
    use rpe_intake::ImageTransport;
    let server = Server::start();
    let transport = UreqTransport::new(&server.endpoint, StdDuration::from_secs(5)).unwrap();
    assert_eq!(transport.image_limits(), Some(ImageLimits::BUILT_IN));

    let mut answer = crate::image_server::capabilities();
    let set = |status: u16, body: String| {
        server.state.lock().unwrap().capabilities = Some((status, body));
    };
    answer["images"]["max_count"] = 2.into();
    answer["images"]["max_bytes"] = 99_999_999.into();
    answer["images"]["media_types"] = serde_json::json!(["image/jpeg"]);
    set(200, answer.to_string());
    let limits = transport.image_limits().unwrap();
    assert_eq!((limits.max_count, limits.max_bytes), (2, 358_400));
    assert!(limits.jpeg && !limits.png);

    for (status, body) in [
        (400, answer.to_string()),
        (503, answer.to_string()),
        (201, answer.to_string()),
        (302, String::new()),
        (200, "not json".into()),
        (200, "{}".into()),
        (200, answer.to_string().replace("\"2\"", "\"3\"")),
        (200, answer.to_string().replace("max_count", "count")),
        (200, answer.to_string().replace("image/jpeg", "image/gif")),
    ] {
        set(status, body.clone());
        assert_eq!(transport.image_limits(), None, "{status} {body}");
    }
    let closed = UreqTransport::new("http://127.0.0.1:1", StdDuration::from_secs(5)).unwrap();
    assert_eq!(closed.image_limits(), None);
}

#[test]
fn a_server_without_images_gets_the_text_under_the_same_id() {
    let fixture = Fixture::new();
    fixture.server.state.lock().unwrap().images_off = true;
    let (mut client, report) = fixture.queued();

    assert_eq!(
        client.process_due().unwrap(),
        [delivered(report.submission_id, true, 0)]
    );

    assert_eq!(fixture.server.calls(), [SUBMIT, TEXT]);
    assert_eq!(
        fixture.server.request(1).body,
        report.to_json_bytes(start()).unwrap()
    );
    assert_eq!(fixture.saved(), 0);
}

#[test]
fn a_report_taken_before_images_were_switched_off_is_not_sent_twice() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    fixture.server.fault(SUBMIT, Fault::LoseResponse);
    let (next, text_delivered, _) = waiting(client.attempt(report.submission_id).unwrap());
    assert!(!text_delivered);

    fixture.server.state.lock().unwrap().images_off = true;
    fixture.clock.advance(next - start());
    assert_eq!(
        client.attempt(report.submission_id).unwrap(),
        delivered(report.submission_id, false, 0)
    );
    assert_eq!(fixture.server.state.lock().unwrap().reports.len(), 1);
    assert_eq!(fixture.saved(), 0);
}

#[test]
fn busy_servers_and_no_network_mean_waiting_as_long_as_asked() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    let id = report.submission_id;
    fixture
        .server
        .fault(SUBMIT, Fault::Answer(429, "rate_limited", Some(600)));
    let (next, ..) = waiting(client.attempt(id).unwrap());
    assert_eq!(next, start() + Duration::seconds(600));
    assert_eq!(client.attempt(id).unwrap(), ImageOutcome::NotDue(id));

    fixture.clock.advance(Duration::seconds(600));
    let mut offline = fixture.client_to("http://127.0.0.1:1");
    let (next, text_delivered, sent) = waiting(offline.attempt(id).unwrap());
    assert!(!text_delivered && sent == 0);

    fixture.clock.advance(next - fixture.clock.now());
    assert_eq!(client.attempt(id).unwrap(), delivered(id, true, 2));
}

#[test]
fn a_restart_asks_for_the_token_again_and_sends_only_what_is_missing() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    let id = report.submission_id;
    fixture
        .server
        .fault(NEXT_PUT, Fault::Answer(200, "validation_failed", None));
    // The first answer is not an acknowledgement, so it is tried again.
    let (next, text_delivered, sent) = waiting(client.attempt(id).unwrap());
    assert!(text_delivered && sent == 0);
    fixture.clock.advance(next - start());
    fixture.server.fault(NEXT_PUT, Fault::LoseResponse);
    waiting(client.attempt(id).unwrap());
    drop(client);
    assert!(files_under(&fixture.root())
        .iter()
        .all(|file| !String::from_utf8_lossy(file).contains(TOKEN)));

    let mut restarted = fixture.client();
    restarted.retry_now(id).unwrap();
    assert_eq!(restarted.attempt(id).unwrap(), delivered(id, true, 2));
    assert_eq!(fixture.server.calls(), [SUBMIT, PUT, PUT, SUBMIT, PUT, PUT]);
    assert_eq!(
        fixture.server.request(0).body,
        fixture.server.request(3).body
    );
}

#[test]
fn a_restart_after_one_image_skips_it() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    let id = report.submission_id;
    // The first upload succeeds, the second finds the server busy.
    let second = images()[1].bytes.clone();
    fixture.server.fault(NEXT_PUT, Fault::Pass);
    fixture.server.fault(
        NEXT_PUT,
        Fault::Answer(503, "temporarily_unavailable", None),
    );
    let (next, _, sent) = waiting(client.attempt(id).unwrap());
    assert_eq!(sent, 1);
    fixture.clock.advance(next - start());
    drop(client);

    let mut restarted = fixture.client();
    assert_eq!(restarted.attempt(id).unwrap(), delivered(id, true, 2));
    let calls = fixture.server.calls();
    assert_eq!(calls, [SUBMIT, PUT, PUT, SUBMIT, PUT]);
    assert_eq!(fixture.server.request(4).body, second);
}

#[test]
fn images_switched_off_after_the_text_arrived_do_not_resend_it() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    fixture.server.fault(
        NEXT_PUT,
        Fault::Answer(503, "temporarily_unavailable", None),
    );
    let (next, ..) = waiting(client.attempt(report.submission_id).unwrap());
    drop(client);
    fixture.server.state.lock().unwrap().images_off = true;
    fixture.clock.advance(next - start());

    assert_eq!(
        fixture.client().attempt(report.submission_id).unwrap(),
        delivered(report.submission_id, true, 0)
    );
    assert_eq!(fixture.server.calls(), [SUBMIT, PUT, SUBMIT]);
}

#[test]
fn a_refused_image_leaves_the_others_and_the_text() {
    for code in ["image_rejected", "attachment_mismatch"] {
        let fixture = Fixture::new();
        let (mut client, report) = fixture.queued();
        fixture
            .server
            .fault(NEXT_PUT, Fault::Answer(400, code, None));
        assert_eq!(
            client.process_due().unwrap(),
            [delivered(report.submission_id, true, 1)]
        );
        assert_eq!(fixture.saved(), 0);
    }
}

#[test]
fn a_closed_report_stops_the_uploads() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    fixture
        .server
        .fault(NEXT_PUT, Fault::Answer(404, "attachment_unavailable", None));
    assert_eq!(
        client.process_due().unwrap(),
        [delivered(report.submission_id, true, 0)]
    );
    assert_eq!(fixture.server.calls(), [SUBMIT, PUT]);
}

#[test]
fn a_wait_past_the_upload_window_ends_with_the_text_delivered() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    fixture
        .server
        .fault(NEXT_PUT, Fault::Answer(429, "rate_limited", Some(7_200)));
    assert_eq!(
        client.process_due().unwrap(),
        [delivered(report.submission_id, true, 0)]
    );
    assert_eq!(fixture.saved(), 0);
}

#[test]
fn a_window_that_closed_while_the_app_was_shut_needs_no_request() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    fixture.server.fault(
        NEXT_PUT,
        Fault::Answer(503, "temporarily_unavailable", None),
    );
    waiting(client.attempt(report.submission_id).unwrap());
    drop(client);
    fixture.clock.advance(Duration::hours(2));

    let mut restarted = fixture.client();
    assert_eq!(
        restarted.process_due().unwrap(),
        [delivered(report.submission_id, true, 0)]
    );
    assert_eq!(fixture.server.calls().len(), 2);
    assert_eq!(fixture.saved(), 0);
}

#[test]
fn lasting_server_errors_on_images_end_with_the_text_alone() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    let id = report.submission_id;
    for attempt in 1..=12 {
        fixture
            .server
            .fault(SUBMIT, Fault::Answer(503, "internal_error", None));
        let outcome = client.attempt(id).unwrap();
        if attempt < 12 {
            let (next, ..) = waiting(outcome);
            fixture.clock.advance(next - fixture.clock.now());
            client.retry_now(id).unwrap();
        } else {
            assert_eq!(outcome, delivered(id, true, 0));
        }
    }
}

#[test]
fn a_refused_report_keeps_its_text_and_images_until_deleted() {
    let fixture = Fixture::new();
    fixture.server.state.lock().unwrap().images_off = true;
    fixture
        .server
        .fault(TEXT, Fault::Answer(400, "validation_failed", None));
    // The v2 refusal comes first, so the fault waits for the v1 request.
    let (mut client, report) = fixture.queued();
    let id = report.submission_id;

    let outcome = client.attempt(id).unwrap();
    assert!(
        matches!(outcome, ImageOutcome::Refused { .. }),
        "{outcome:?}"
    );
    assert!(client.process_due().unwrap().is_empty());
    let mut restarted = fixture.client();
    let state = restarted.queue_state().unwrap();
    assert!(matches!(
        state.entries[0].status,
        QueueEntryStatus::PermanentlyFailed { .. }
    ));
    assert_eq!(restarted.submission(id), Some(report));
    let saved = restarted.images(id);
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[1].bytes, images()[1].bytes);
    assert_eq!(saved[1].role, ImageRole::SupportingImage);
    assert_eq!((saved[0].width, saved[0].height), (8, 8));

    assert!(restarted.delete(id).unwrap());
    assert_eq!(fixture.saved(), 0);
}

#[test]
fn an_undelivered_report_expires() {
    let fixture = Fixture::new();
    let (_, report) = fixture.queued();
    fixture.clock.advance(Duration::days(30));
    assert_eq!(
        fixture.client().process_due().unwrap(),
        [ImageOutcome::Expired(report.submission_id)]
    );
    assert!(fixture.server.calls().is_empty());
    assert_eq!(fixture.saved(), 0);
}

#[test]
fn leftovers_of_a_crash_are_cleared_and_damage_is_reported() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    let id = report.submission_id;
    let root = fixture.root();
    let leftover = |name: &str| {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("att_half"), b"half").unwrap();
    };
    leftover(".new-crashed");
    leftover(".trash-crashed");
    fs::write(root.join(id.to_string()).join(".half.tmp"), b"{").unwrap();
    fs::write(root.join(".DS_Store"), b"system").unwrap();
    let damaged = SubmissionId::new().to_string();
    leftover(&damaged);

    // A directory that may still be being written is left alone.
    let state = client.queue_state().unwrap();
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.corrupt.len(), 1);
    assert_eq!(state.corrupt[0].file_name, damaged);
    assert!(root.join(".new-crashed").exists());
    assert!(!root.join(".trash-crashed").exists());
    assert!(matches!(
        client.delete_corrupt("../x"),
        Err(SpoolError::UnsafeFileName)
    ));

    // Much later, the abandoned and unreadable directories go too.
    fixture.clock.advance(Duration::days(20_000));
    client.queue_state().unwrap();
    // Only the system's file is left.
    assert_eq!(fixture.saved(), 1);
}

#[test]
fn a_missing_or_changed_image_file_is_left_out() {
    let fixture = Fixture::new();
    let (mut client, report) = fixture.queued();
    let directory = fixture.root().join(report.submission_id.to_string());
    let mut files = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| !path.ends_with("report.json"));
    fs::remove_file(files.next().unwrap()).unwrap();
    fs::write(files.next().unwrap(), b"changed").unwrap();

    assert_eq!(
        client.process_due().unwrap(),
        [delivered(report.submission_id, true, 0)]
    );
    assert_eq!(fixture.server.calls(), [SUBMIT]);
}

#[test]
fn only_plain_feedback_with_one_to_four_images_is_queued() {
    let fixture = Fixture::new();
    let client = fixture.client();
    let report = report();
    assert!(client.enqueue(&report, &[]).is_err());
    let five = vec![images()[0].clone(); 5];
    assert!(client.enqueue(&report, &five).is_err());
    let mut large = images();
    large[0].bytes = vec![0; 358_401];
    assert!(client.enqueue(&report, &large).is_err());
    assert_eq!(fixture.saved(), 0);

    client.enqueue(&report, &images()).unwrap();
    // Saving the same report again changes nothing.
    client.enqueue(&report, &images()).unwrap();
    assert!(matches!(
        client.enqueue(&report, &images()[..1]),
        Err(SpoolError::IdCollision)
    ));
    assert_eq!(fixture.saved(), 1);
}

#[test]
fn a_full_queue_refuses_more() {
    let fixture = Fixture::new();
    let client = ImageFeedbackClient::new(
        ImageSpool::new(
            fixture.root(),
            SpoolPolicy {
                max_items: 1,
                ..SpoolPolicy::default()
            },
        ),
        UreqTransport::new(&fixture.server.endpoint, StdDuration::from_secs(5)).unwrap(),
        fixture.clock.clone(),
        NoJitter,
        BackoffPolicy::default(),
    );
    client.enqueue(&report(), &images()).unwrap();
    assert!(matches!(
        client.enqueue(&report(), &images()),
        Err(SpoolError::ItemLimit(1))
    ));
}
