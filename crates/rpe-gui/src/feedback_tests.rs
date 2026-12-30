//! Send Feedback against a server on this computer. Nothing here can reach the
//! real one: the worker refuses any other address in a test build.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{accesskit::Role, Event, Key};
use egui_kittest::{kittest::NodeT, kittest::Queryable, Harness};
use rpe_intake::{
    canonical_request_sha256, Payload, SpoolPolicy, SpoolStore, Submission, TransportError,
};

use super::report::{self, Draft, Kind, Limited};
use super::*;
use crate::a11y_harness::{self as app_harness, App, UIS};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const RECEIPT: &str = "01890f4c-7c00-7000-8000-000000000001";
const ACCEPT: u8 = 0;
const DOWN: u8 = 1;
const REFUSE: u8 = 2;

pub(super) struct Server {
    url: String,
    mode: Arc<AtomicU8>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Server {
    pub(super) fn start(mode: u8) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mode = Arc::new(AtomicU8::new(mode));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (now, seen) = (mode.clone(), requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
                let (status, reply) = match now.load(Ordering::SeqCst) {
                    // Asked whether images are taken. This server takes none.
                    _ if body.is_empty() => ("404 Not Found", Vec::new()),
                    DOWN => continue,
                    REFUSE => ("400 Bad Request", Vec::new()),
                    _ => {
                        seen.lock().unwrap().push(body.clone());
                        ("202 Accepted", receipt(&body))
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.len()
                );
                let _ = stream.write_all(&reply);
            }
        });
        Self {
            url,
            mode,
            requests,
        }
    }

    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    fn received(&self) -> Vec<Submission> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(|body| Submission::from_json(body, Utc::now()).unwrap())
            .collect()
    }
}

fn receipt(body: &[u8]) -> Vec<u8> {
    let sent = Submission::from_json(body, Utc::now()).unwrap();
    serde_json::to_vec(&serde_json::json!({
        "schema_version": "1",
        "receipt_id": RECEIPT,
        "submission_id": sent.submission_id.to_string(),
        "received_at": "2026-01-02T03:04:06Z",
        "canonical_request_sha256": canonical_request_sha256(body).unwrap(),
        "status": "accepted",
    }))
    .unwrap()
}

pub(super) type Window = Harness<'static, FeedbackFlow>;

fn flow(dir: &std::path::Path, server: &Server) -> FeedbackFlow {
    FeedbackFlow::new(dir.to_owned(), server.url.clone(), SHA.into())
}

pub(super) fn window(flow: FeedbackFlow) -> Window {
    let mut h = Harness::new_ui_state(
        |ui, flow: &mut FeedbackFlow| flow.ui(ui.ctx(), &mut String::new()),
        flow,
    );
    h.set_size(egui::vec2(900., 900.));
    h.run_steps(3);
    h
}

pub(super) fn opened(mut flow: FeedbackFlow) -> Window {
    flow.open();
    window(flow)
}

pub(super) fn fill(h: &mut Window, title: &str, description: &str) {
    h.state_mut().draft.title = title.into();
    h.state_mut().draft.description = description.into();
    h.run_steps(3);
}

pub(super) fn press(h: &mut Window, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

/// Step until the background work has got there.
pub(super) fn until(h: &mut Window, what: &str, done: impl Fn(&FeedbackFlow) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(h.state()) {
        let f = h.state();
        assert!(
            Instant::now() < end,
            "never {what}: {:?} {:?}",
            f.phase,
            f.notice
        );
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    h.run_steps(3);
}

fn saved(dir: &std::path::Path) -> usize {
    worker::spool(dir)
        .recover(Utc::now())
        .unwrap()
        .entries
        .len()
}

fn sent(flow: &FeedbackFlow) -> bool {
    flow.phase == Phase::Sent(Some(RECEIPT.into()))
}

#[test]
fn a_report_is_sent_and_shows_its_receipt() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "  Crop jumps ", "It moved.\n");
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    h.get_by_label("We received your report. Thank you.");
    assert!(h.query_by_label("Sent. Thank you.").is_none());
    assert!(h
        .query_by_label("The developer team may reach out if they have questions.")
        .is_none());
    h.get_by_label(RECEIPT);
    h.get_by_label("Copy receipt ID").click();
    h.step();
    let copied = h.output().platform_output.commands.iter();
    let copied: Vec<_> = copied.collect();
    assert!(
        copied
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == RECEIPT)),
        "{copied:?}"
    );
    let got = server.received();
    assert_eq!(got.len(), 1);
    assert!(matches!(&got[0].payload, Payload::BugReport(p)
        if p.title == "Crop jumps" && p.description == "It moved."));
    assert_eq!(saved(dir.path()), 0);

    press(&mut h, "Write More Feedback");
    assert!(h.state().draft.is_empty());
    h.get_by_label("Add a title and a description.");
}

#[test]
fn each_kind_becomes_its_own_payload_with_consent_and_no_attachments() {
    for kind in Kind::ALL {
        let draft = Draft {
            kind,
            title: "T".into(),
            description: "D".into(),
            ..Draft::default()
        };
        let s = draft.submission(SHA, None);
        s.to_json_bytes(Utc::now()).unwrap();
        assert!(match &s.payload {
            Payload::BugReport(p) => kind == Kind::Problem && p.title == "T",
            Payload::FeatureRequest(p) => kind == Kind::Suggestion && p.description == "D",
            _ => false,
        });
        assert!(s.consent.report_content && !s.consent.diagnostic_attachment);
        assert!(s.attachments.is_empty());
        assert_eq!(s.app.build_sha, SHA);
        assert!(Draft::from_payload(&s.payload).unwrap().same_report(&draft));
    }
}

#[test]
fn the_largest_report_fits_the_hosted_limit() {
    // Control characters grow the most when written as JSON.
    let draft = Draft {
        kind: Kind::Problem,
        title: "\u{1}".repeat(report::TITLE_BYTES),
        description: "\u{1}".repeat(report::DESCRIPTION_BYTES),
        contact: true,
        email: format!("a@b.{}", "c".repeat(report::EMAIL_BYTES - 4)),
        with_log: true,
    };
    let log = "\u{1}".repeat(report::LOG_BYTES);
    assert_eq!(draft.missing(), None);
    let bytes = draft
        .submission(SHA, Some(&log))
        .to_json_bytes(Utc::now())
        .unwrap();
    assert!(bytes.len() < 256 * 1024, "{}", bytes.len());
}

#[test]
fn text_stops_at_the_last_whole_character_that_fits() {
    use egui::TextBuffer as _;
    let (mut text, mut full) = ("ab".to_owned(), false);
    let mut buffer = Limited {
        text: &mut text,
        max: 9,
        full: &mut full,
    };
    // Two bytes, then a four byte character that fits, then one that doesn't.
    assert_eq!(buffer.insert_text("é😀é", 2), 2);
    assert_eq!(buffer.as_str(), "abé😀");
    assert_eq!(buffer.insert_text("é", 0), 0);
    assert!(*buffer.full);
    buffer.delete_char_range(0..1);
    assert!(!*buffer.full);
}

#[test]
fn typing_and_pasting_past_a_limit_says_so_and_still_sends() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let mut h = opened(flow(dir.path(), &server));
    // The title has the keyboard when the window opens.
    h.event(Event::Text("é".repeat(200)));
    h.run_steps(3);
    assert_eq!(h.state().draft.title, "é".repeat(128));
    h.get_by_label("The title is full. Some text didn't fit.");
    h.get_by_label("Description").focus();
    h.run_steps(2);
    h.event(Event::Paste(format!("a{}", "漢".repeat(6000))));
    h.run_steps(3);
    let characters = (report::DESCRIPTION_BYTES - 1) / 3;
    assert_eq!(h.state().draft.description.len(), 1 + characters * 3);
    h.get_by_label("The description is full. Some text didn't fit.");
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
}

#[test]
fn send_says_why_it_is_unavailable() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let mut h = opened(flow(dir.path(), &server));
    h.get_by_label("Add a title and a description.");
    fill(&mut h, "Title", "  \n ");
    h.get_by_label("Add a description.");
    assert!(h.get_by_label("Send").accesskit_node().is_disabled());
    fill(&mut h, "", "Words");
    h.get_by_label("Add a title.");

    let mut unbuilt = FeedbackFlow::new(dir.path().into(), server.url.clone(), "unknown".into());
    unbuilt.open();
    let mut h = window(unbuilt);
    fill(&mut h, "T", "D");
    h.get_by_label_contains("has no build ID");
    assert!(h.get_by_label("Send").accesskit_node().is_disabled());
    h.state_mut().send();
    assert_eq!(saved(dir.path()), 0);
}

#[test]
fn a_double_click_sends_one_report_and_leaves_the_window_open() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "T", "D");
    let at = h.get_by_label("Send").rect().center();
    for _ in 0..2 {
        for pressed in [true, false] {
            h.event(Event::PointerMoved(at));
            h.event(Event::PointerButton {
                pos: at,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: Default::default(),
            });
            h.step();
        }
        h.run_steps(2);
    }
    until(&mut h, "sent", sent);
    assert!(h.state().open);
    assert_eq!(server.received().len(), 1);
}

#[test]
fn closing_keeps_the_draft_and_escape_closes() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let mut h = opened(flow(dir.path(), &server));
    h.event(Event::Text("Half a thought".into()));
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().open);
    h.state_mut().open();
    h.run_steps(3);
    assert_eq!(h.state().draft.title, "Half a thought");
    press(&mut h, "Close feedback");
    assert!(!h.state().open);
    assert!(server.received().is_empty());
}

#[test]
fn offline_saves_the_report_and_sends_it_later() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(DOWN));
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "T", "D");
    press(&mut h, "Send");
    until(&mut h, "saved", |f| matches!(f.phase, Phase::Saved(_)));
    h.get_by_label("Saved on this computer. Not sent yet.");
    assert_eq!(saved(dir.path()), 1);
    server.set(ACCEPT);
    until(&mut h, "retried", sent);
    assert_eq!(server.received().len(), 1);
    assert_eq!(saved(dir.path()), 0);
}

#[test]
fn a_saved_report_is_sent_after_a_restart() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(DOWN));
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "T", "D");
    press(&mut h, "Send");
    until(&mut h, "saved", |f| matches!(f.phase, Phase::Saved(_)));
    drop(h);
    server.set(ACCEPT);
    let mut h = window(flow(dir.path(), &server));
    until(&mut h, "sent", |f| f.delivered.is_some());
    h.state_mut().open();
    h.run_steps(3);
    h.get_by_label(&format!("Feedback sent. Receipt ID: {RECEIPT}"));
    assert_eq!(server.received().len(), 1);
    assert_eq!(saved(dir.path()), 0);
}

#[test]
fn a_refused_report_keeps_its_text() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(REFUSE));
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "My title", "My words");
    press(&mut h, "Send");
    until(&mut h, "refused", |f| f.notice.is_some());
    assert_eq!(h.state().phase, Phase::Editing);
    assert_eq!(h.state().draft.title, "My title");
    let reason = TransportError::Http {
        status: 400,
        error: None,
    };
    h.get_by_label(&format!(
        "Your feedback wasn't sent. The server refused it: {reason}."
    ));
    assert_eq!(saved(dir.path()), 0, "not sent again by itself");
    server.set(ACCEPT);
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
}

#[test]
fn a_refusal_after_a_restart_waits_for_an_empty_form() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(DOWN));
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "Old title", "Old words");
    press(&mut h, "Send");
    until(&mut h, "saved", |f| matches!(f.phase, Phase::Saved(_)));
    drop(h);
    server.set(REFUSE);
    let mut h = window(flow(dir.path(), &server));
    until(&mut h, "refused", |f| !f.refused.is_empty());
    fill(&mut h, "New title", "");
    h.state_mut().open();
    h.run_steps(3);
    assert_eq!(h.state().draft.title, "New title");
    assert_eq!(saved(dir.path()), 1, "still on disk");
    fill(&mut h, "", "");
    assert_eq!(h.state().draft.title, "Old title");
    assert_eq!(h.state().draft.description, "Old words");
    h.get_by_label_contains("wasn't sent");
    assert_eq!(saved(dir.path()), 0);
}

#[test]
fn the_crash_report_queue_and_the_feedback_queue_stay_apart() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let crashes = SpoolStore::new(
        dir.path().join("intake").join("spool"),
        SpoolPolicy::default(),
    );
    let draft = Draft {
        kind: Kind::Suggestion,
        title: "T".into(),
        description: "D".into(),
        ..Draft::default()
    };
    let crash = draft.submission(SHA, None);
    crashes.enqueue(&crash, Utc::now()).unwrap();
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "Mine", "D");
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    assert_eq!(server.received().len(), 1);
    assert_eq!(crashes.recover(Utc::now()).unwrap().entries.len(), 1);

    // And the crash worker leaves a saved feedback report alone.
    let feedback = worker::spool(dir.path());
    let mine = draft.submission(SHA, None);
    feedback.enqueue(&mine, Utc::now()).unwrap();
    let crash_worker = crate::panic_worker::PanicWorker::spawn(
        crate::panic_worker::WorkerConfig {
            data_dir: dir.path().into(),
            endpoint_override: Some(server.url.clone()),
        },
        egui::Context::default(),
    );
    let end = Instant::now() + Duration::from_secs(20);
    while server.received().len() < 2 {
        assert!(Instant::now() < end, "the crash spool was never drained");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(crash_worker);
    assert_eq!(server.received()[1].submission_id, crash.submission_id);
    assert_eq!(
        feedback.submission(mine.submission_id, Utc::now()).unwrap(),
        Some(mine)
    );
}

#[test]
fn an_email_address_goes_only_when_contact_is_allowed() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "T", "D");
    assert!(h.query_by_label("Email").is_none(), "off by default");
    press(&mut h, "Allow contacting me about this");
    h.get_by_label("Add your email address.");
    h.get_by_label("Email").focus();
    h.run_steps(2);
    h.event(Event::Text("me@example".into()));
    h.run_steps(3);
    h.get_by_label("Check your email address.");
    assert!(h.get_by_label("Send").accesskit_node().is_disabled());
    h.event(Event::Text(".com ".into()));
    h.run_steps(3);
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    h.get_by_label("We received your report. Thank you.");
    h.get_by_label("The developer team may reach out if they have questions.");
    // Each report asks again, and changing your mind leaves the address out.
    press(&mut h, "Write More Feedback");
    assert!(!h.state().draft.contact && h.state().draft.email.is_empty());
    fill(&mut h, "T", "D");
    h.state_mut().draft.email = "me@example.com".into();
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    assert!(h
        .query_by_label("The developer team may reach out if they have questions.")
        .is_none());
    let words: Vec<_> = server
        .received()
        .iter()
        .map(|s| match &s.payload {
            Payload::BugReport(p) => p.description.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(words, ["D\n\nContact allowed: me@example.com", "D"]);
}

#[test]
fn addresses_with_a_slip_are_caught() {
    for (email, fine) in [
        ("a@b.co", true),
        ("first.last+tag@mail.example.org", true),
        ("jürgen@müller.example", true),
        ("a", false),
        ("a@b", false),
        ("@b.co", false),
        ("a@b.", false),
        ("a@.co", false),
        ("a b@c.co", false),
        ("a@b@c.co", false),
    ] {
        let draft = Draft {
            title: "T".into(),
            description: "D".into(),
            contact: true,
            email: email.into(),
            ..Draft::default()
        };
        assert_eq!(draft.missing().is_none(), fine, "{email}");
        if fine {
            let sent = draft.submission(SHA, None).payload;
            assert_eq!(Draft::from_payload(&sent).unwrap().email, email);
        }
    }
}

/// A log as the app writes it, with things that must not leave the computer.
fn write_log(dir: &std::path::Path, last: &str) {
    let logs = dir.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let at = "2026-01-02 03:04:05.678 -08:00 INFO ";
    let text = format!(
        "{at} opened catalog: C:\\Photos\\Smith\\a.rpedb\n\
         {at} Created Develop version \"Smith wedding\".\n{at} {last}\n"
    );
    std::fs::write(logs.join("app.log"), text).unwrap();
}

fn sent_log(server: &Server) -> Option<String> {
    let last = server.received().pop().unwrap();
    let log = match last.payload {
        Payload::BugReport(p) => p.actual,
        Payload::FeatureRequest(_) => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(last.consent.diagnostic_attachment, log.is_some());
    log
}

#[test]
fn a_problem_carries_the_log_exactly_as_shown() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    write_log(dir.path(), "Develop edit saved.");
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "T", "D");
    assert!(h.query_by_label("App log").is_none(), "closed at first");
    press(&mut h, "What gets shared");
    let shown = h.get_by_role_and_label(Role::MultilineTextInput, "App log");
    let shown = shown.accesskit_node().value().unwrap();
    assert!(shown.starts_with("Classic UI, window "));
    assert!(shown.contains("Develop edit saved.") && !shown.contains("Smith"));
    // Whatever is logged meanwhile waits for the next report.
    write_log(dir.path(), "Later.");
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    assert_eq!(sent_log(&server).as_deref(), Some(shown.as_str()));

    press(&mut h, "Write More Feedback");
    fill(&mut h, "T", "D");
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    assert!(sent_log(&server).unwrap().ends_with("Later."));
}

#[test]
fn the_log_can_be_left_out_and_never_goes_with_a_suggestion() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    write_log(dir.path(), "Develop edit saved.");
    let mut h = opened(flow(dir.path(), &server));
    fill(&mut h, "T", "D");
    press(&mut h, "Include the recent app log");
    assert!(h.query_by_label_contains("the app log and").is_none());
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    assert_eq!(sent_log(&server), None);

    press(&mut h, "Write More Feedback");
    fill(&mut h, "T", "D");
    press(&mut h, "Suggestion");
    assert!(h.query_by_label("Include the recent app log").is_none());
    assert!(h.query_by_label_contains("the app log and").is_none());
    press(&mut h, "Send");
    until(&mut h, "sent", sent);
    assert_eq!(sent_log(&server), None);
}

#[test]
fn a_test_build_never_has_the_real_address() {
    let config = FeedbackFlow::production().config.unwrap();
    assert!(config.endpoint.starts_with("http://127.0.0.1:"));
}

/// The whole app, with feedback pointed at `server`.
pub(super) fn app(preview: bool, dir: &std::path::Path, server: &Server) -> App {
    let (app, _) = crate::smoke_helpers::app_with_photos(1);
    let mut h = app_harness::launch(app, preview);
    if preview {
        h.state_mut().session.enter_module(crate::Module::Library);
    }
    h.state_mut().support_flow.feedback = flow(dir, server);
    app_harness::settle(&mut h);
    h
}

pub(super) fn is_open(h: &App) -> bool {
    h.query_by_label("What gets shared").is_some()
}

#[test]
fn both_interfaces_open_it_from_the_file_menu_and_from_settings() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    for preview in UIS {
        let why = app_harness::name(preview);
        let mut h = app(preview, dir.path(), &server);
        app_harness::click(&mut h, "File");
        app_harness::click(&mut h, "Send Feedback…");
        assert!(is_open(&h), "{why}: File");
        app_harness::press(&mut h, Key::Escape);
        assert!(!is_open(&h), "{why}");

        app_harness::click(&mut h, "File");
        let settings = if preview { "Settings" } else { "Settings..." };
        app_harness::click(&mut h, settings);
        app_harness::click(&mut h, "Support");
        app_harness::click(&mut h, "Send Feedback…");
        assert!(is_open(&h), "{why}: Settings");
        // Escape closes this window and leaves Settings open under it.
        app_harness::press(&mut h, Key::Escape);
        assert!(!is_open(&h), "{why}");
        assert!(h.state().overlays.settings.is_some(), "{why}");
    }
}

/// Press Tab until the control with this label has the keyboard.
pub(super) fn tab_to(h: &mut App, label: &str) {
    for _ in 0..300 {
        app_harness::press(h, Key::Tab);
        let found = h
            .query_all_by_label(label)
            .any(|n| n.accesskit_node().is_focused());
        if found {
            return;
        }
    }
    panic!("Tab never reached {label:?}");
}

pub(super) fn type_text(h: &mut App, text: &str) {
    h.event(Event::Text(text.into()));
    app_harness::settle(h);
}

#[test]
fn it_can_be_sent_with_the_keyboard_alone() {
    for preview in UIS {
        let why = app_harness::name(preview);
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
        let mut h = app(preview, dir.path(), &server);
        tab_to(&mut h, "File");
        app_harness::press(&mut h, Key::Enter);
        tab_to(&mut h, "Send Feedback…");
        app_harness::press(&mut h, Key::Enter);
        assert!(is_open(&h), "{why}");
        type_text(&mut h, "Keys");
        app_harness::press(&mut h, Key::Tab);
        let description = h.get_by_role_and_label(Role::MultilineTextInput, "Description");
        assert!(description.accesskit_node().is_focused(), "{why}");
        type_text(&mut h, "No pointer");
        tab_to(&mut h, "Send");
        app_harness::press(&mut h, Key::Enter);
        let end = Instant::now() + Duration::from_secs(20);
        while h.query_by_label(RECEIPT).is_none() {
            assert!(Instant::now() < end, "{why}: never sent");
            std::thread::sleep(Duration::from_millis(10));
            h.step();
        }
        app_harness::press(&mut h, Key::Escape);
        assert!(!is_open(&h), "{why}");
        assert_eq!(server.received().len(), 1, "{why}");
    }
}

#[test]
fn an_assigned_shortcut_opens_it() {
    for preview in UIS {
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
        let mut h = app(preview, dir.path(), &server);
        h.state_mut().settings_flow.keymap =
            crate::keymap::Keymap::from_config("app.send-feedback = F1").unwrap();
        app_harness::press(&mut h, Key::F1);
        assert!(is_open(&h), "{}", app_harness::name(preview));
    }
}

#[test]
fn description_box_keeps_width_and_concentric_focus_ring_when_overflowing() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
    let mut h = app(true, dir.path(), &server);
    h.state_mut().support_flow.feedback.open();
    app_harness::settle(&mut h);
    let title_w = h
        .get_by_role_and_label(Role::TextInput, "Title")
        .rect()
        .width();
    app_harness::press(&mut h, Key::Tab);
    let desc = h.get_by_role_and_label(Role::MultilineTextInput, "Description");
    assert!(desc.accesskit_node().is_focused());
    let short_w = desc.rect().width();
    let ring_colors = [
        egui::Color32::from_rgb(130, 190, 255),
        egui::Color32::from_rgb(0, 90, 200),
    ];
    let find_ring = |h: &App| {
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if ring_colors.contains(&r.stroke.color) => Some(r.clone()),
                _ => None,
            })
            .expect("keyboard focus ring on Description")
    };
    let short_ring = find_ring(&h);
    assert!(
        (short_ring.rect.width() - (title_w + 4.)).abs() < 2.,
        "description frame width {} should match title width {}",
        short_ring.rect.width() - 4.,
        title_w
    );
    assert_eq!(short_ring.corner_radius, egui::CornerRadius::same(20));

    h.state_mut().support_flow.feedback.draft.description = (0..25)
        .map(|i| format!("Line {i}: long description line that overflows the 160pt box."))
        .collect::<Vec<_>>()
        .join("\n");
    h.run_steps(15);
    let long_w = h
        .get_by_role_and_label(Role::MultilineTextInput, "Description")
        .rect()
        .width();
    let long_ring = find_ring(&h);
    assert!(
        (short_w - long_w).abs() < 0.5,
        "text width shifted on overflow: {short_w} -> {long_w}"
    );
    assert!(
        (short_ring.rect.width() - long_ring.rect.width()).abs() < 0.5
            && (short_ring.rect.height() - long_ring.rect.height()).abs() < 0.5,
        "outer frame changed on overflow: {:?} -> {:?}",
        short_ring.rect,
        long_ring.rect
    );
    assert_eq!(long_ring.corner_radius, egui::CornerRadius::same(20));
}

#[test]
fn sent_screen_uses_inline_copy_icon_and_kind_specific_confirmation() {
    for preview in UIS {
        let why = app_harness::name(preview);
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start(ACCEPT));
        let mut h = app(preview, dir.path(), &server);
        app_harness::click(&mut h, "File");
        app_harness::click(&mut h, "Send Feedback…");
        app_harness::click(&mut h, "Suggestion");
        let title = h.get_by_role_and_label(Role::TextInput, "Title");
        assert_eq!(
            title.accesskit_node().placeholder(),
            Some("Short summary of the suggestion"),
            "{why}"
        );
        app_harness::click(&mut h, "Problem");
        let title = h.get_by_role_and_label(Role::TextInput, "Title");
        assert_eq!(
            title.accesskit_node().placeholder(),
            Some("Short summary of the problem"),
            "{why}"
        );
        app_harness::click(&mut h, "Suggestion");
        app_harness::click(&mut h, "Allow contacting me about this");

        let email_label = h.get_by_role_and_label(Role::Label, "Email").rect();
        let email_input = h.get_by_role_and_label(Role::TextInput, "Email");
        assert_eq!(
            email_input.accesskit_node().placeholder(),
            Some("name@example.com"),
            "{why}"
        );
        let email_rect = email_input.rect();
        assert!(
            email_rect.min.x > email_label.max.x
                && (email_rect.center().y - email_label.center().y).abs() < 6.,
            "{why}: email label {email_label:?} and input {email_rect:?} should share one row"
        );

        let flow = &mut h.state_mut().support_flow.feedback;
        flow.draft.title = "Idea".into();
        flow.draft.description = "Add this".into();
        flow.draft.email = "me@example.com".into();
        app_harness::settle(&mut h);
        app_harness::click(&mut h, "Send");
        let end = Instant::now() + Duration::from_secs(20);
        while h.query_by_label(RECEIPT).is_none() {
            assert!(Instant::now() < end, "{why}: never sent");
            std::thread::sleep(Duration::from_millis(10));
            h.step();
        }
        app_harness::settle(&mut h);

        h.get_by_label("We received your feedback. Thank you.");
        h.get_by_label("The developer team may reach out if they have questions.");
        let label_rect = h.get_by_label("Receipt ID").rect();
        let id_rect = h.get_by_label(RECEIPT).rect();
        let copy_rect = h.get_by_label("Copy receipt ID").rect();
        assert!(
            id_rect.min.x >= label_rect.max.x
                && copy_rect.min.x >= id_rect.max.x
                && (copy_rect.center().y - id_rect.center().y).abs() < 6.,
            "{why}: receipt row should be inline: label={label_rect:?} id={id_rect:?} copy={copy_rect:?}"
        );
        if preview {
            assert!(
                (copy_rect.width() - 32.).abs() < 1. && (copy_rect.height() - 32.).abs() < 1.,
                "{why}: expected 32x32 circle icon button, got {copy_rect:?}"
            );
        }

        tab_to(&mut h, "Copy receipt ID");
        let mut copied = false;
        for pressed in [true, false] {
            h.event(Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            });
            h.step();
            copied |= h
                .output()
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == RECEIPT));
        }
        assert!(
            copied,
            "{why}: Enter on Copy receipt ID should copy the receipt"
        );

        // Narrow window and light appearance stay within the viewport.
        h.ctx.set_visuals(egui::Visuals::light());
        h.set_size(egui::vec2(420., 420.));
        app_harness::settle(&mut h);
        let view = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 420.));
        for label in [
            "We received your feedback. Thank you.",
            "The developer team may reach out if they have questions.",
            "Copy receipt ID",
            "Close",
        ] {
            let rect = h.get_by_label(label).rect();
            assert!(
                view.contains_rect(rect),
                "{why} narrow: {label} at {rect:?}"
            );
        }
    }
}
