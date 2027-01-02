use super::*;
use crate::a11y_harness::{click, launch, settle, App};
use crate::smoke_helpers::app_with_photos;
use egui_kittest::kittest::Queryable;

const LONG: &str = "Removed 0 photos from the catalog; could not move nikon_d2h.NEF: \
    the Recycle Bin is turned off for this drive, so the file was kept (and 12 more)";

fn say(h: &mut App, message: &str) {
    h.state_mut().status = message.into();
    settle(h);
}

fn shown(h: &App, message: &str) -> bool {
    h.query_by_label(message).is_some()
}

fn wait(h: &mut App, seconds: f64) {
    let now = h.ctx.input(|i| i.time);
    h.input_mut().time = Some(now + seconds);
    h.step();
    h.input_mut().time = None;
    settle(h);
}

#[test]
fn a_problem_is_shown_whole_until_dismissed_and_again_if_it_returns() {
    let mut h = launch(app_with_photos(3).0, true);
    h.set_size(egui::vec2(720., 480.));
    settle(&mut h);
    say(&mut h, LONG);
    let text = h.get_by_label(LONG).rect();
    assert!(text.height() > 40., "wrapped, not cut off: {text}");
    assert!(h.ctx.content_rect().contains_rect(text), "{text}");
    wait(&mut h, 600.);
    assert!(shown(&h, LONG), "a problem waits for the person");
    click(&mut h, "Dismiss message");
    assert!(!shown(&h, LONG));
    say(&mut h, LONG);
    assert!(shown(&h, LONG));
}

#[test]
fn ordinary_messages_leave_by_themselves_and_startup_is_quiet() {
    let mut h = launch(app_with_photos(3).0, true);
    let start = h.state().status.clone();
    assert!(!start.is_empty() && !shown(&h, &start));
    say(&mut h, "Copied 3 files to D:/out");
    assert!(shown(&h, "Copied 3 files to D:/out"));
    wait(&mut h, 20.);
    assert!(!shown(&h, "Copied 3 files to D:/out"));
}

#[test]
fn successful_import_dismisses_itself_but_failures_stay_visible() {
    for (bad_file, message) in [(false, "imported 1"), (true, "imported 1, 1 failed")] {
        let source = tempfile::tempdir().unwrap();
        std::fs::write(
            source.path().join("frame.dng"),
            rpe_core::test_support::dcp_pair().0,
        )
        .unwrap();
        if bad_file {
            std::fs::write(source.path().join("broken.arw"), b"invalid RAW").unwrap();
        }

        let catalog = rpe_catalog::Catalog::open_in_memory().unwrap();
        let mut h = launch(RpeApp::new(catalog), true);
        let ctx = h.ctx.clone();
        crate::app_import::preview_folder(h.state_mut(), &ctx, source.path().display().to_string());
        crate::smoke_helpers::pump_scan_until_done(h.state_mut(), &ctx);
        h.state_mut()
            .import_flow
            .overlay
            .as_mut()
            .unwrap()
            .extract_frames = false;
        settle(&mut h);
        click(&mut h, "Confirm import");
        click(&mut h, "Import checked photos");
        crate::smoke_helpers::pump_import_until_done(h.state_mut());
        settle(&mut h);

        assert_eq!(h.state().status, message);
        assert!(shown(&h, message));
        wait(&mut h, 20.);
        assert_eq!(shown(&h, message), bad_file);
    }
}

#[test]
fn cards_stack_instead_of_overlapping() {
    let mut h = launch(app_with_photos(3).0, true);
    let (exporter, _results) = crate::export::hand_driven();
    h.state_mut().export_flow.exporter = exporter;
    let release = rpe_update::test_support::sample_release("v999.0.0");
    h.state_mut().update_flow.last_check =
        Some(crate::update_check::UpdateCheckOutcome::Available {
            version: rpe_update::Version::parse_tag("v999.0.0").unwrap(),
            release,
        });
    say(&mut h, LONG);
    let rect = |id: &str| h.ctx.memory(|m| m.area_rect(Id::new(id))).unwrap();
    let (update, work, message) = (rect("update_toast"), rect("background work"), rect(AREA));
    assert!(!update.intersects(work), "{update} {work}");
    assert!(!work.intersects(message), "{work} {message}");
    assert!(!update.intersects(message), "{update} {message}");
}

#[test]
fn wording_decides_what_is_a_problem() {
    for text in [
        LONG,
        "Couldn\u{2019}t save the undo. Try again.",
        "import failed: disk full",
        "Backup is not usable: too new",
    ] {
        assert!(is_problem(text), "{text}");
    }
    for text in [
        "Copied 3 files to D:/out",
        "Develop edit saved.",
        "6 asset(s)",
    ] {
        assert!(!is_problem(text), "{text}");
    }
}

#[test]
fn disk_deletion_stays_visible_until_the_worker_finishes() {
    let (app, ids) = app_with_photos(3);
    let mut h = launch(app, true);
    let worker = h.state_mut().overlays.deletion.hand_driven(&ids);
    let progress = if cfg!(windows) {
        "Moving photos to the Recycle Bin…"
    } else {
        "Moving photos to Trash…"
    };
    settle(&mut h);
    assert!(shown(&h, progress));
    wait(&mut h, 60.);
    assert!(shown(&h, progress));
    worker.send(Default::default()).unwrap();
    h.state_mut().pump_deletion();
    settle(&mut h);
    assert!(!shown(&h, progress));
}

#[test]
fn interrupted_session_is_visible_on_the_first_frame() {
    let (mut app, _) = app_with_photos(1);
    app.status = crate::session_exit::NOTICE.into();
    let mut harness = launch(app, true);
    assert!(shown(&harness, crate::session_exit::NOTICE));
    click(&mut harness, "Dismiss message");
    assert!(!shown(&harness, crate::session_exit::NOTICE));
}

#[test]
fn routine_develop_save_uses_header_status_without_a_toast() {
    let (app, _) = app_with_photos(1);
    let mut h = launch(app, true);
    say(&mut h, DEVELOP_SAVED);
    assert!(!shown(&h, "Dismiss message"));
    assert!(shown(&h, "✓") || shown(&h, DEVELOP_SAVED));
    say(&mut h, "Couldn't save Develop edit.");
    assert!(shown(&h, "Dismiss message"));
}

#[test]
fn export_reveal_requires_a_single_file_or_common_folder() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first.jpg");
    let second = root.path().join("second.jpg");
    let elsewhere = tempfile::tempdir().unwrap();
    let third = elsewhere.path().join("third.jpg");
    for file in [&first, &second, &third] {
        std::fs::write(file, b"photo").unwrap();
    }
    assert!(matches!(
        Reveal::for_exports(std::slice::from_ref(&first)),
        Some(Reveal::File(path)) if path == first
    ));
    assert!(matches!(
        Reveal::for_exports(&[first.clone(), second]),
        Some(Reveal::Folder(path)) if path == root.path()
    ));
    assert!(Reveal::for_exports(&[first, third]).is_none());
    assert!(Reveal::for_exports(&[root.path().join("missing.jpg")]).is_none());
}

#[test]
fn export_notice_keeps_reveal_below_the_count_in_a_narrow_window() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("export.jpg");
    std::fs::write(&file, b"photo").unwrap();
    for new_ui in [false, true] {
        let mut h = egui_kittest::Harness::new_ui_state(
            move |ui, app| {
                v2::enable(ui.ctx(), new_ui);
                show(app, ui.ctx());
            },
            app_with_photos(1).0,
        );
        h.set_size(egui::vec2(250., 480.));
        let ctx = h.ctx.clone();
        let outcome = crate::export::ExportOutcome {
            exported: vec![file.clone()],
            canceled: false,
            failed: vec![],
        };
        export_finished(h.state_mut(), &ctx, &outcome);
        settle(&mut h);
        let text = h.get_by_label(&outcome.summary()).rect();
        let button = h.get_by_label(reveal_label()).rect();
        assert!(text.bottom() <= button.top(), "{text:?}, {button:?}");
        assert!(ctx.content_rect().contains_rect(text));
        assert!(ctx.content_rect().contains_rect(button));
    }
}
