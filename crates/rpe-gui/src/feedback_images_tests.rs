//! Images with feedback, against a stand-in server on 127.0.0.1.

#[allow(dead_code)]
#[path = "../../rpe-intake/tests/support/image_server.rs"]
mod image_server;

use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::{vec2, ColorImage, Event, Key, UserData, ViewportCommand, ViewportId};
use egui_kittest::{kittest::NodeT, kittest::Queryable, Harness};
use image_server::{Fault, Server, RECEIPT_ID};
use rpe_intake::ImageRole;

use super::tests::{app, fill, is_open, opened, press, tab_to, type_text, until, window, Window};
use super::*;
use crate::a11y_harness::{self as app_harness, App, UIS};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
/// Two red-and-blue halves, so a test can tell the picture from a blank one.
const SIZE: [usize; 2] = [640, 400];

fn flow(dir: &Path, url: &str) -> FeedbackFlow {
    FeedbackFlow::new(dir.to_owned(), url.into(), SHA.into())
}

/// A window that knows the server takes images.
fn ready(dir: &Path, server: &Server) -> Window {
    let mut h = opened(flow(dir, &server.endpoint));
    until(&mut h, "told the limits", |f| f.images.limits.is_some());
    h
}

fn file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let picture = image::RgbImage::from_fn(300, 200, |x, _| image::Rgb([x as u8, 90, 40]));
    picture.save(&path).unwrap();
    path
}

fn choose(h: &mut Window, files: Vec<PathBuf>) {
    h.state_mut().images.picked = files;
    press(h, "Choose images…");
    until(h, "added", |f| !f.images.busy());
}

fn screen() -> ColorImage {
    let mut image = ColorImage::filled(SIZE, egui::Color32::RED);
    for (at, pixel) in image.pixels.iter_mut().enumerate() {
        if at % SIZE[0] >= SIZE[0] / 2 {
            *pixel = egui::Color32::BLUE;
        }
    }
    image
}

fn asked_for<S>(h: &Harness<'_, S>) -> Option<UserData> {
    let commands = &h.output().viewport_output[&ViewportId::ROOT].commands;
    commands.iter().find_map(|command| match command {
        ViewportCommand::Screenshot(data) => Some(data.clone()),
        _ => None,
    })
}

fn reply(user_data: UserData) -> Event {
    Event::Screenshot {
        viewport_id: ViewportId::ROOT,
        user_data,
        image: screen().into(),
    }
}

/// Step until the screenshot is asked for. The window is not in that frame.
fn request<S>(h: &mut Harness<'_, S>) -> UserData {
    for _ in 0..40 {
        h.step();
        if let Some(data) = asked_for(h) {
            assert!(h.query_by_label("Send Feedback").is_none(), "still drawn");
            assert!(h.query_by_label("Send").is_none(), "still drawn");
            return data;
        }
    }
    panic!("no screenshot was asked for");
}

fn add_screenshot(h: &mut Window) {
    h.get_by_label("Take screenshot").click();
    let data = request(h);
    h.event(reply(data));
    h.step();
    until(h, "added", |f| !f.images.busy());
}

fn delivered(f: &FeedbackFlow) -> bool {
    f.phase == Phase::Sent(Some(RECEIPT_ID.into()))
}

fn saved(dir: &Path) -> usize {
    let root = dir.join("intake").join("feedback-images");
    std::fs::read_dir(root).map_or(0, |entries| entries.count())
}

fn uploads(server: &Server) -> usize {
    server.state.lock().unwrap().stored.len()
}

fn focused<S>(h: &Harness<'_, S>, label: &str) -> bool {
    h.get_by_label(label).accesskit_node().is_focused()
}

fn disabled(h: &Window, label: &str) -> bool {
    h.get_by_label(label).accesskit_node().is_disabled()
}

fn capability_requests(server: &Server) -> usize {
    let asked = |call: &&String| call.as_str() == "GET /v2/capabilities";
    server.calls().iter().filter(asked).count()
}

/// Every label and value in the window, in order.
fn contents(h: &Window) -> Vec<String> {
    h.query_all_by(|_| true)
        .map(|n| {
            let n = n.accesskit_node();
            format!("{:?} {:?} {:?}", n.role(), n.label(), n.value())
        })
        .collect()
}

#[test]
fn a_server_without_images_leaves_the_window_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start();
    server.state.lock().unwrap().images_off = true;
    let mut h = opened(flow(dir.path(), &server.endpoint));
    fill(&mut h, "T", "D");
    // Nothing answers on the discard port: the same as being offline.
    let mut offline = opened(flow(dir.path(), "http://127.0.0.1:9"));
    fill(&mut offline, "T", "D");
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while capability_requests(&server) == 0 {
        assert!(std::time::Instant::now() < end, "never asked");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(100));
    h.run_steps(5);
    offline.run_steps(5);
    for h in [&h, &offline] {
        assert!(h.query_by_label("Images").is_none());
        assert!(h.query_by_label("Take screenshot").is_none());
        assert!(h.query_by_label("Choose images…").is_none());
        assert!(h.query_by_label_contains("your images").is_none());
    }
    assert_eq!(contents(&h), contents(&offline));
    assert_eq!(capability_requests(&server), 1, "once per opening");

    press(&mut h, "Send");
    until(&mut h, "sent", delivered);
    let calls = server.calls();
    assert!(
        calls.contains(&"POST /v1/submissions/general".into()),
        "{calls:?}"
    );
    assert!(!calls.iter().any(|c| c.starts_with("POST /v2")));
    press(&mut h, "Close feedback");
    h.state_mut().open();
    h.run_steps(3);
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while capability_requests(&server) < 2 {
        assert!(std::time::Instant::now() < end, "not asked again");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}

#[test]
fn images_are_attached_previewed_removed_and_limited() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut limits = image_server::capabilities();
    limits["images"]["max_count"] = 2.into();
    server.state.lock().unwrap().capabilities = Some((200, limits.to_string()));
    let mut h = ready(dir.path(), &server);
    h.get_by_label("Images");

    let notes = dir.path().join("notes.png");
    std::fs::write(&notes, "not a picture").unwrap();
    choose(&mut h, vec![notes]);
    h.get_by_label("This file isn't a JPEG or PNG image.");
    assert!(h.state().images.pictures.is_empty());

    choose(&mut h, vec![file(dir.path(), "a.png")]);
    assert!(h.query_by_label_contains("isn't a JPEG").is_none());
    h.get_by_label("Image 1");
    assert!(h.query_by_label_contains("your images").is_none());
    press(&mut h, "What gets shared");
    h.get_by_label_contains("what you enter above, your images, the time");
    press(&mut h, "What gets shared");
    assert_eq!(
        h.state().images.pictures[0].image.role,
        ImageRole::SupportingImage
    );

    press(&mut h, "Image 1");
    assert!(focused(&h, "Close picture"));
    h.key_press(Key::Escape);
    h.run_steps(5);
    assert!(h.query_by_label("Close picture").is_none());
    assert!(h.state().open, "Escape closes the picture first");
    assert!(focused(&h, "Image 1"));
    press(&mut h, "Image 1");
    press(&mut h, "Close picture");
    assert!(h.query_by_label("Close picture").is_none());

    let more = vec![file(dir.path(), "b.jpg"), file(dir.path(), "c.png")];
    choose(&mut h, more);
    assert_eq!(h.state().images.pictures.len(), 2);
    h.get_by_label("You can send up to 2 images. Some weren't added.");
    h.get_by_label("You can send up to 2 images.");
    assert!(disabled(&h, "Take screenshot") && disabled(&h, "Choose images…"));
    press(&mut h, "Remove Image 2");
    add_screenshot(&mut h);
    assert!(
        focused(&h, "Screenshot 2"),
        "the button is off at the limit"
    );

    // A suggestion takes images too, and keeps the ones already there.
    press(&mut h, "Suggestion");
    h.get_by_label("Screenshot 2");
    press(&mut h, "Remove Image 1");
    assert_eq!(h.state().images.pictures.len(), 1);
    h.get_by_label("Screenshot 1");
    assert!(h.query_by_label("Screenshot 2").is_none(), "renumbered");
    assert!(focused(&h, "Take screenshot"));

    // Closing keeps them.
    press(&mut h, "Close feedback");
    h.state_mut().open();
    until(&mut h, "told the limits", |f| f.images.limits.is_some());
    h.get_by_label("Screenshot 1");
}

#[test]
fn a_screenshot_leaves_the_feedback_window_out() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "My title", "My words");
    h.get_by_label("Take screenshot").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    let data = request(&mut h);
    // Someone else's screenshot is not taken for ours.
    h.event(reply(UserData::new("another feature")));
    h.step();
    assert!(h.state().images.pictures.is_empty());
    assert!(h.query_by_label("Send Feedback").is_none());
    h.event(reply(data));
    h.step();
    until(&mut h, "added", |f| !f.images.busy());
    h.get_by_label("Send Feedback");
    h.get_by_label("Screenshot 1");
    assert_eq!(h.state().draft.title, "My title");
    assert_eq!(h.state().draft.description, "My words");
    assert!(focused(&h, "Take screenshot"), "keyboard kept");
    let shot = &h.state().images.pictures[0].image;
    assert_eq!(shot.role, ImageRole::Screenshot);
    assert_eq!((shot.width, shot.height), (640, 400));
    let pixels = image::load_from_memory(&shot.bytes).unwrap().into_rgb8();
    let (left, right) = (pixels.get_pixel(100, 200).0, pixels.get_pixel(540, 200).0);
    assert!(left[0] > 200 && left[2] < 60, "{left:?}");
    assert!(right[2] > 200 && right[0] < 60, "{right:?}");
}

#[test]
fn a_screenshot_that_never_arrives_says_so() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "T", "D");
    h.get_by_label("Take screenshot").click();
    let late = request(&mut h);
    h.run_steps(12);
    h.get_by_label("Couldn't take a screenshot. Try again.");
    h.get_by_label("Send Feedback");
    h.event(reply(late));
    h.run_steps(3);
    assert!(h.state().images.pictures.is_empty());
}

#[test]
fn a_report_and_all_its_images_are_sent() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "T", "D");
    add_screenshot(&mut h);
    choose(&mut h, vec![file(dir.path(), "a.png")]);
    press(&mut h, "Send");
    until(&mut h, "sent", delivered);
    h.get_by_label("We received your report. Thank you.");
    assert!(h.query_by_label("All 2 images were received.").is_none());
    h.get_by_label(RECEIPT_ID);
    assert_eq!(uploads(&server), 2);
    assert_eq!(saved(dir.path()), 0);
    assert!(h.state().images.pictures.is_empty(), "textures freed");

    let state = server.state.lock().unwrap();
    let posted = state.log.iter().find(|r| r.method == "POST");
    let body: serde_json::Value = serde_json::from_slice(&posted.unwrap().body).unwrap();
    assert_eq!(body["consent"]["disclosure_version"], "feedback-3");
    let roles: Vec<_> = body["attachments"].as_array().unwrap().clone();
    assert_eq!(roles[0]["role"], "screenshot");
    assert_eq!(roles[1]["role"], "supporting_image");
    drop(state);

    press(&mut h, "Write More Feedback");
    assert!(h.state().draft.is_empty() && h.state().images.pictures.is_empty());
    h.get_by_label("Take screenshot");
}

#[test]
fn a_partial_send_says_how_many_did_not_arrive() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "T", "D");
    add_screenshot(&mut h);
    add_screenshot(&mut h);
    server.fault("PUT", Fault::Answer(400, "image_rejected", None));
    press(&mut h, "Send");
    until(&mut h, "sent", delivered);
    h.get_by_label("1 of 2 images didn't arrive.");
    assert_eq!(uploads(&server), 1);
}

#[test]
fn images_still_waiting_are_said_to_be_waiting() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "T", "D");
    add_screenshot(&mut h);
    server.fault("PUT", Fault::Answer(503, "service_unavailable", Some(600)));
    press(&mut h, "Send");
    until(&mut h, "waiting", |f| matches!(f.phase, Phase::Saved(_)));
    h.get_by_label("Your report was sent. Some images haven't been sent yet.");
}

#[test]
fn offline_reports_with_images_are_delivered_after_a_restart() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "T", "D");
    add_screenshot(&mut h);
    let down = Fault::Answer(503, "service_unavailable", Some(600));
    server.fault("POST /v2", down);
    press(&mut h, "Send");
    until(&mut h, "saved", |f| matches!(f.phase, Phase::Saved(_)));
    h.get_by_label("Saved on this computer. Not sent yet.");
    assert_eq!(saved(dir.path()), 1);
    drop(h);

    let mut h = window(flow(dir.path(), &server.endpoint));
    until(&mut h, "sent", |f| f.delivered.is_some());
    h.state_mut().open();
    h.run_steps(3);
    h.get_by_label(&format!(
        "Feedback sent. Receipt ID: {RECEIPT_ID}. The image was received."
    ));
    assert_eq!(uploads(&server), 1);
    assert_eq!(saved(dir.path()), 0);
}

fn refuse(server: &Server) {
    for route in ["POST /v2", "POST /v1"] {
        server.fault(route, Fault::Answer(400, "validation_failed", None));
    }
}

#[test]
fn a_refused_report_gives_back_its_text_and_images() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "My title", "My words");
    add_screenshot(&mut h);
    choose(&mut h, vec![file(dir.path(), "a.png")]);
    refuse(&server);
    press(&mut h, "Send");
    until(&mut h, "refused", |f| f.notice.is_some());
    assert_eq!(h.state().phase, Phase::Editing);
    assert_eq!(h.state().draft.title, "My title");
    h.get_by_label("Screenshot 1");
    h.get_by_label("Image 2");
    assert_eq!(saved(dir.path()), 0, "not sent again by itself");
    press(&mut h, "Send");
    until(&mut h, "sent", delivered);
    h.get_by_label("We received your report. Thank you.");
    assert!(h.query_by_label("All 2 images were received.").is_none());
    assert_eq!(uploads(&server), 2);
}

#[test]
fn a_refusal_after_a_restart_gives_back_images_to_an_empty_form() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    fill(&mut h, "Old title", "Old words");
    add_screenshot(&mut h);
    let down = Fault::Answer(503, "service_unavailable", Some(600));
    server.fault("POST /v2", down);
    press(&mut h, "Send");
    until(&mut h, "saved", |f| matches!(f.phase, Phase::Saved(_)));
    drop(h);

    refuse(&server);
    // The server no longer says it takes images. The pictures still show.
    server.state.lock().unwrap().capabilities = Some((404, String::new()));
    let mut h = window(flow(dir.path(), &server.endpoint));
    until(&mut h, "refused", |f| !f.refused.is_empty());
    h.state_mut().open();
    h.run_steps(5);
    assert_eq!(h.state().draft.title, "Old title");
    h.get_by_label("Screenshot 1");
    h.get_by_label("Remove Screenshot 1");
    assert!(h.query_by_label("Take screenshot").is_none());
    assert_eq!(saved(dir.path()), 0);
}

#[test]
#[should_panic(expected = "a test tried to send feedback to https://example.test")]
fn a_test_build_never_uploads_to_another_address() {
    let _ = worker::transport("https://example.test".into(), Duration::from_secs(1));
}

/// The whole app, with the File menu's window open and the limits known.
fn app_ready(preview: bool, dir: &Path, server: &Server) -> App {
    // The shared helper wants its own server type; only its address differs.
    let unused = super::tests::Server::start(0);
    let mut h = app(preview, dir, &unused);
    h.state_mut().support_flow.feedback = flow(dir, &server.endpoint);
    app_harness::settle(&mut h);
    tab_to(&mut h, "File");
    app_harness::press(&mut h, Key::Enter);
    tab_to(&mut h, "Send Feedback…");
    app_harness::press(&mut h, Key::Enter);
    assert!(is_open(&h));
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while h.query_by_label("Take screenshot").is_none() {
        assert!(std::time::Instant::now() < end, "never offered");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    app_harness::settle(&mut h);
    h
}

fn app_until(h: &mut App, label: &str) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while h.query_by_label(label).is_none() {
        assert!(std::time::Instant::now() < end, "never showed {label}");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    app_harness::settle(h);
}

#[test]
fn images_work_with_the_keyboard_alone_in_both_interfaces() {
    for preview in UIS {
        let why = app_harness::name(preview);
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
        let mut h = app_ready(preview, dir.path(), &server);
        type_text(&mut h, "Keys");
        app_harness::press(&mut h, Key::Tab);
        type_text(&mut h, "No pointer");
        for count in 1..=2 {
            tab_to(&mut h, "Take screenshot");
            for pressed in [true, false] {
                h.event(Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                });
            }
            let data = request(&mut h);
            h.event(reply(data));
            app_until(&mut h, &format!("Screenshot {count}"));
            assert!(focused(&h, "Take screenshot"), "{why}: keyboard kept");
        }

        tab_to(&mut h, "Screenshot 1");
        app_harness::press(&mut h, Key::Enter);
        h.get_by_label("Close picture");
        app_harness::press(&mut h, Key::Escape);
        assert!(h.query_by_label("Close picture").is_none(), "{why}");
        assert!(is_open(&h) && focused(&h, "Screenshot 1"), "{why}");

        tab_to(&mut h, "Remove Screenshot 2");
        app_harness::press(&mut h, Key::Enter);
        assert!(h.query_by_label("Screenshot 2").is_none(), "{why}");

        tab_to(&mut h, "Send");
        app_harness::press(&mut h, Key::Enter);
        app_until(&mut h, "We received your report. Thank you.");
        assert!(
            h.query_by_label("The image was received.").is_none(),
            "{why}"
        );
        assert_eq!(uploads(&server), 1, "{why}");
    }
}

#[test]
fn a_small_window_scrolls_and_keeps_send_and_close_in_view() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut h = ready(dir.path(), &server);
    h.set_size(vec2(420., 420.));
    h.run_steps(3);
    fill(&mut h, "T", "D");
    add_screenshot(&mut h);
    add_screenshot(&mut h);
    let view = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(420., 420.));
    for label in ["Send", "Close", "Take screenshot"] {
        let rect = h.get_by_label(label).rect();
        assert!(view.contains_rect(rect), "{label} at {rect:?}");
    }
    h.get_by_label("Remove Screenshot 2").focus();
    h.run_steps(10);
    let rect = h.get_by_label("Remove Screenshot 2").rect();
    assert!(view.contains_rect(rect), "scrolled into view: {rect:?}");
    let send = h.get_by_label("Send").rect();
    assert!(view.contains_rect(send) && !send.intersects(rect));
}

/// All text in the last frame, whether or not a control says it.
fn painted<S>(h: &Harness<'_, S>) -> String {
    fn collect(shape: &egui::Shape, all: &mut String) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, all)),
            egui::Shape::Text(text) => *all += &format!("{}\n", text.galley.text()),
            _ => {}
        }
    }
    let mut all = String::new();
    for shape in &h.output().shapes {
        collect(&shape.shape, &mut all);
    }
    all
}

#[test]
fn a_screenshot_shows_the_app_without_settings_or_the_feedback_window() {
    for preview in UIS {
        let why = app_harness::name(preview);
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
        let (app, _) = crate::smoke_helpers::app_with_photos(1);
        // A real frame rate, or closing windows fade out between two frames.
        let mut h = app_harness::launch_at(app, preview, 1. / 60.);
        h.state_mut().session.enter_module(crate::Module::Library);
        h.state_mut().support_flow.feedback = flow(dir.path(), &server.endpoint);
        h.state_mut().open_settings_overlay();
        let settings = h.state_mut().overlays.settings.as_mut().unwrap();
        settings.tab = crate::SettingsTab::Support;
        settings.clip_overlay_flash ^= true;
        h.run_steps(60);
        app_harness::click(&mut h, "Send Feedback…");
        type_text(&mut h, "Kept");
        app_until(&mut h, "Take screenshot");
        let before = painted(&h);
        for text in ["Send Feedback\n", "Settings\n", "Diagnostic bundle\n"] {
            assert!(before.contains(text), "{why}: {text} in {before}");
        }

        h.get_by_label("Take screenshot").click();
        let data = request(&mut h);
        // The picture is of the frame after the one that asks for it.
        for frame in 0..2 {
            let text = painted(&h);
            assert!(
                text.contains("0.arw"),
                "{why}, {frame}: the photo in {text}"
            );
            for gone in ["Feedback", "Settings\n", "Diagnostic", "Take screenshot"] {
                assert!(!text.contains(gone), "{why}, {frame}: {gone} in {text}");
            }
            h.step();
        }
        h.event(reply(data));
        app_until(&mut h, "Screenshot 1");
        h.run_steps(60);
        assert!(is_open(&h), "{why}");
        assert_eq!(h.state().support_flow.feedback.draft.title, "Kept");
        let settings = h.state().overlays.settings.as_ref().expect("Settings");
        assert!(settings.tab == crate::SettingsTab::Support, "{why}");
        assert!(settings.is_dirty(), "{why}: unsaved changes kept");
        assert!(painted(&h).contains("Diagnostic bundle\n"), "{why}");
    }
}

#[test]
fn images_stay_inside_the_window_with_their_remove_buttons() {
    for preview in UIS {
        let why = app_harness::name(preview);
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
        let mut h = app_ready(preview, dir.path(), &server);
        // Short enough to scroll, which takes some of the width.
        h.set_size(vec2(1440., 850.));
        app_harness::settle(&mut h);
        let sizes = [(1920, 1128), (1920, 1128), (1600, 12), (8, 8)];
        let files = sizes.iter().enumerate().map(|(at, &(width, height))| {
            let path = dir.path().join(format!("{at}.png"));
            image::RgbImage::new(width, height).save(&path).unwrap();
            path
        });
        h.state_mut().support_flow.feedback.images.picked = files.collect();
        app_harness::click(&mut h, "Choose images…");
        app_until(&mut h, "Image 4");
        let title = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Title");
        let (left, right) = (title.rect().left(), title.rect().right());
        for at in 1..=4 {
            let image = h.get_by_label(&format!("Image {at}")).rect();
            let button = h.get_by_label(&format!("Remove Image {at}")).rect();
            assert!(image.contains_rect(button), "{why}: {image:?} {button:?}");
            assert!(left <= image.left() && image.right() <= right, "{why} {at}");
        }
        let top = |at: usize| h.get_by_label(&format!("Image {at}")).rect().top();
        assert_eq!(top(1), top(2), "{why}: side by side");
        // Wider than the rest, the switch would run under the edge.
        let contact = h.get_by_label("Allow contacting me about this").rect();
        assert!(contact.right() <= right + 1., "{why}: {contact:?} {right}");

        // The button removes. It does not open the image under it.
        app_harness::click(&mut h, "Remove Image 1");
        assert!(h.query_by_label("Close picture").is_none(), "{why}");
        assert!(h.query_by_label("Image 4").is_none(), "{why}");
    }
}

fn hover_files<S>(h: &mut Harness<'_, S>, paths: &[PathBuf]) {
    h.input_mut().hovered_files = paths
        .iter()
        .cloned()
        .map(|path| egui::HoveredFile {
            path: Some(path),
            ..Default::default()
        })
        .collect();
    h.step();
    h.input_mut().hovered_files.clear();
}

fn drop_files_raw<S>(h: &mut Harness<'_, S>, paths: Vec<PathBuf>) {
    h.input_mut().dropped_files = paths
        .into_iter()
        .map(|path| egui::DroppedFile {
            path: Some(path),
            ..Default::default()
        })
        .collect();
    h.step();
}

#[test]
fn dropped_images_are_attached_validated_and_sent() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    let mut limits = image_server::capabilities();
    limits["images"]["max_count"] = 2.into();
    server.state.lock().unwrap().capabilities = Some((200, limits.to_string()));
    let mut h = ready(dir.path(), &server);

    h.get_by_label("Or drop JPEG or PNG files here.");
    let a = file(dir.path(), "a.png");
    let b = file(dir.path(), "b.jpg");
    let c = file(dir.path(), "c.png");
    let notes = dir.path().join("notes.txt");
    std::fs::write(&notes, "not a picture").unwrap();

    // Hovering paints the feedback drop target scrim.
    hover_files(&mut h, std::slice::from_ref(&a));
    assert!(painted(&h).contains("Drop images to attach"));
    h.step();
    assert!(!painted(&h).contains("Drop images to attach"));

    // Folders and unsupported files are rejected with clear errors.
    drop_files_raw(&mut h, vec![dir.path().to_owned()]);
    until(&mut h, "folder rejected", |f| !f.images.busy());
    h.get_by_label("Folders can't be attached.");
    assert!(h.state().images.pictures.is_empty());

    drop_files_raw(&mut h, vec![notes.clone()]);
    until(&mut h, "text rejected", |f| !f.images.busy());
    h.get_by_label("This file isn't a JPEG or PNG image.");
    assert!(h.state().images.pictures.is_empty());

    // A mixed drop attaches valid images and names the rejected file.
    drop_files_raw(&mut h, vec![a.clone(), notes]);
    until(&mut h, "mixed drop finished", |f| !f.images.busy());
    h.get_by_label("Image 1");
    h.get_by_label("notes.txt: This file isn't a JPEG or PNG image.");
    assert_eq!(h.state().images.pictures.len(), 1);
    assert_eq!(
        h.state().images.pictures[0].image.role,
        ImageRole::SupportingImage
    );

    // Dropping while an enlarged preview is open is ignored.
    press(&mut h, "Image 1");
    h.get_by_label("Close picture");
    hover_files(&mut h, std::slice::from_ref(&b));
    assert!(!painted(&h).contains("Drop images to attach"));
    drop_files_raw(&mut h, vec![b.clone()]);
    h.run_steps(3);
    assert_eq!(h.state().images.pictures.len(), 1);
    press(&mut h, "Close picture");

    // Exceeding the remaining room attaches up to the limit and notes the overflow.
    drop_files_raw(&mut h, vec![b, c.clone()]);
    until(&mut h, "second drop finished", |f| !f.images.busy());
    assert_eq!(h.state().images.pictures.len(), 2);
    h.get_by_label("You can send up to 2 images. Some weren't added.");
    assert!(h
        .query_by_label("Or drop JPEG or PNG files here.")
        .is_none());

    // Once full, hovering and dropping explain the limit instead of saying "Some weren't added."
    hover_files(&mut h, std::slice::from_ref(&c));
    assert!(painted(&h).contains("You can send up to 2 images."));
    assert!(!painted(&h).contains("Drop images to attach"));
    drop_files_raw(&mut h, vec![c.clone()]);
    h.run_steps(3);
    assert_eq!(h.state().images.pictures.len(), 2);
    assert!(h.query_by_label_contains("Some weren't added").is_none());

    // Sending delivers all dropped images and ignores further drops once sent.
    fill(&mut h, "Dropped", "From file manager");
    press(&mut h, "Send");
    until(&mut h, "sent", delivered);
    h.get_by_label("We received your report. Thank you.");
    assert!(h.query_by_label("All 2 images were received.").is_none());
    assert_eq!(uploads(&server), 2);
    hover_files(&mut h, std::slice::from_ref(&c));
    assert!(!painted(&h).contains("Drop images to attach"));
    drop_files_raw(&mut h, vec![c]);
    h.run_steps(3);
    assert!(h.state().images.pictures.is_empty());
}

#[test]
fn a_server_without_images_ignores_dropped_files() {
    let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
    server.state.lock().unwrap().images_off = true;
    let mut h = opened(flow(dir.path(), &server.endpoint));
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while capability_requests(&server) == 0 {
        assert!(std::time::Instant::now() < end, "never asked");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(100));
    h.run_steps(5);

    let a = file(dir.path(), "a.png");
    hover_files(&mut h, std::slice::from_ref(&a));
    assert!(!painted(&h).contains("Drop images to attach"));
    drop_files_raw(&mut h, vec![a]);
    h.run_steps(5);
    assert!(h.state().images.pictures.is_empty());
    assert!(h.state().images.errors.is_empty());
    assert!(h
        .query_by_label("Or drop JPEG or PNG files here.")
        .is_none());
}

#[test]
fn dropping_images_in_send_feedback_works_in_both_interfaces_without_triggering_import() {
    for preview in UIS {
        let why = app_harness::name(preview);
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
        let mut h = app_ready(preview, dir.path(), &server);
        type_text(&mut h, "Drag and drop");
        app_harness::press(&mut h, Key::Tab);
        type_text(&mut h, "Attached by dragging");

        let a = file(dir.path(), "a.png");
        let b = file(dir.path(), "b.jpg");
        hover_files(&mut h, std::slice::from_ref(&a));
        let overlay = painted(&h);
        assert!(
            overlay.contains("Drop images to attach"),
            "{why}: {overlay}"
        );
        assert!(
            !overlay.contains("Drop to review photos for import"),
            "{why}: import drop stole hover"
        );

        drop_files_raw(&mut h, vec![a, b]);
        app_until(&mut h, "Image 2");
        assert!(
            h.state().import_flow.overlay.is_none(),
            "{why}: import overlay opened on feedback drop"
        );
        assert_eq!(h.state().support_flow.feedback.draft.title, "Drag and drop");
        assert_eq!(
            h.state().support_flow.feedback.draft.description,
            "Attached by dragging"
        );

        app_harness::click(&mut h, "Send");
        app_until(&mut h, "We received your report. Thank you.");
        assert!(
            h.query_by_label("All 2 images were received.").is_none(),
            "{why}"
        );
        assert_eq!(uploads(&server), 2, "{why}");
    }
}

#[test]
fn drop_zone_centers_buttons_and_hint_in_both_interfaces() {
    for preview in UIS {
        let why = app_harness::name(preview);
        let (dir, server) = (tempfile::tempdir().unwrap(), Server::start());
        let h = app_ready(preview, dir.path(), &server);
        let title = h
            .get_by_role_and_label(egui::accesskit::Role::TextInput, "Title")
            .rect();
        let shot = h.get_by_label("Take screenshot").rect();
        let choose = h.get_by_label("Choose images…").rect();
        let hint = h.get_by_label("Or drop JPEG or PNG files here.").rect();

        // Both buttons sit side by side on one centered row.
        assert!(
            (shot.center().y - choose.center().y).abs() <= 2.,
            "{why}: {shot:?} {choose:?}"
        );
        let row_center_x = (shot.left() + choose.right()) * 0.5;
        assert!(
            (row_center_x - title.center().x).abs() <= 4.,
            "{why}: buttons center {row_center_x} vs title center {}",
            title.center().x
        );
        // The drop hint sits centered directly below the buttons.
        assert!(
            hint.top() >= shot.bottom(),
            "{why}: hint {hint:?} above buttons {shot:?}"
        );
        assert!(
            (hint.center().x - title.center().x).abs() <= 4.,
            "{why}: hint center {} vs title center {}",
            hint.center().x,
            title.center().x
        );
    }
}
