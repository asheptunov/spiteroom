//! Real pointer and keyboard input on the recovery screen.
use super::*;
use crate::v2;
use egui_kittest::{kittest::NodeT, kittest::Queryable, Harness};
use rpe_catalog::BackupReason;

struct State {
    screen: RecoveryScreen,
    recovered: bool,
}

/// A catalog that cannot open, with `count` good backups of it.
fn broken(count: usize) -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    let backups = (0..count)
        .map(|_| catalog.backup(BackupReason::Manual).unwrap().path)
        .collect();
    drop(catalog);
    std::fs::write(&path, "not a catalog").unwrap();
    (dir, path, backups)
}

/// The state older releases could leave behind (#543).
fn half_upgrade(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    bytes[60..64].copy_from_slice(&3_i32.to_be_bytes());
    std::fs::write(path, bytes).unwrap();
}

/// An 800 by 600 window at 200% interface size, the largest offered.
fn small(path: &Path, preview: bool, error: &str) -> Harness<'static, State> {
    let screen = RecoveryScreen::new(path.to_path_buf(), error.to_owned());
    let mut h = Harness::builder()
        .with_size(egui::vec2(400., 300.))
        .build_ui_state(
            move |ui, state: &mut State| {
                if preview != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), preview);
                }
                if !state.recovered {
                    if let RecoveryOutcome::Recovered(_) = state.screen.ui(ui) {
                        state.recovered = true;
                    }
                }
            },
            State {
                screen,
                recovered: false,
            },
        );
    h.run_steps(8);
    h
}

fn on_screen(h: &Harness<'_, State>, label: &str) {
    let rect = h.get_by_label(label).rect();
    let screen = h.ctx.content_rect();
    assert!(screen.contains_rect(rect), "{label} at {rect:?}");
}

fn click(h: &mut Harness<'_, State>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(8);
}

/// Scroll as far as needed, then click with the pointer.
fn reach(h: &mut Harness<'_, State>, label: &str, nth: usize) {
    h.query_all_by_label(label).nth(nth).unwrap().scroll_to_me();
    h.run_steps(30);
    h.query_all_by_label(label).nth(nth).unwrap().click();
    h.run_steps(8);
}

fn wait_for_summaries(h: &mut Harness<'_, State>) {
    for _ in 0..500 {
        h.run_steps(2);
        if h.query_all_by_label("Checking…").next().is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("backup summaries never arrived");
}

#[test]
fn a_very_long_error_leaves_every_action_and_the_list_in_reach() {
    let error = "CREATE TABLE something (id INTEGER PRIMARY KEY);\n".repeat(300);
    for preview in [false, true] {
        let (_dir, path, _) = broken(2);
        let mut h = small(&path, preview, &error);
        for label in [
            "Retry",
            "Open another catalog…",
            "New catalog…",
            "Backups",
            "Error details",
        ] {
            on_screen(&h, label);
        }
        assert!(h.query_by_label(&error).is_none(), "closed until asked");

        click(&mut h, "Error details");
        on_screen(&h, "Backups");
        h.get_by_label("Copy error").scroll_to_me();
        h.run_steps(30);
        h.get_by_label("Copy error").click();
        let mut copied = false;
        for _ in 0..6 {
            h.step();
            copied |= h.output().platform_output.commands.iter().any(
                |command| matches!(command, egui::OutputCommand::CopyText(text) if *text == error),
            );
        }
        assert!(copied);

        reach(&mut h, "Backups", 0);
        wait_for_summaries(&mut h);
        h.query_all_by_label("Restore…").next().unwrap();
        on_screen(&h, "Back");
    }
}

#[test]
fn many_backups_can_each_be_reached_and_say_what_they_hold() {
    let (_dir, path, backups) = broken(30);
    std::fs::write(&backups[0], "not a catalog either").unwrap();
    for preview in [false, true] {
        let mut h = small(&path, preview, "file is not a database");
        click(&mut h, "Backups");
        wait_for_summaries(&mut h);
        let rows = h.query_all_by_label("Restore…").count();
        assert!(rows >= 30);
        let format = rpe_catalog::store::SCHEMA_VERSION;
        assert!(
            h.query_all_by_label(&format!("No photos, format {format}"))
                .count()
                >= 29
        );
        h.get_by_label("Can’t be opened");
        // The oldest manual backup is the unreadable one, at the bottom.
        let oldest = h
            .state()
            .screen
            .backups
            .iter()
            .position(|b| b.path == backups[0])
            .unwrap();
        reach(&mut h, "Restore…", oldest);
        h.get_by_label("This backup: Can’t be opened");
        reach(&mut h, "Restore", 0);
        h.get_by_label(
            "That backup can’t be opened. Your catalog wasn’t changed. Try another backup.",
        );
        assert!(h.query_all_by_label("Restore…").count() >= 30);
        assert_eq!(std::fs::read(&path).unwrap(), b"not a catalog");
    }
}

#[test]
fn a_restore_that_will_not_reopen_keeps_the_old_file_and_the_other_backups() {
    for preview in [false, true] {
        let (dir, path, backups) = broken(2);
        half_upgrade(&backups[1]);
        let mut h = small(&path, preview, "file is not a database");
        click(&mut h, "Backups");
        wait_for_summaries(&mut h);
        h.get_by_label("Can’t be opened");
        let listed = h.state().screen.backups.len();
        let bad = h
            .state()
            .screen
            .backups
            .iter()
            .position(|b| b.path == backups[1])
            .unwrap();
        reach(&mut h, "Restore…", bad);
        reach(&mut h, "Restore", 0);
        h.get_by_label(
            "The restored backup couldn’t be opened. Your previous catalog file was kept. \
             Try another backup.",
        );
        assert!(!h.state().recovered);
        assert!(h.state().screen.backups.len() > listed, "list is refreshed");
        let kept = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .any(|p| std::fs::read(p).is_ok_and(|bytes| bytes == b"not a catalog"));
        assert!(kept);

        let good = h
            .state()
            .screen
            .backups
            .iter()
            .position(|b| b.path == backups[0])
            .unwrap();
        wait_for_summaries(&mut h);
        reach(&mut h, "Restore…", good);
        reach(&mut h, "Restore", 0);
        assert!(h.state().recovered);
    }
}

/// Tab until the named control has focus, and check that it is visible.
fn tab_to(h: &mut Harness<'_, State>, label: &str) {
    for _ in 0..40 {
        h.key_press(egui::Key::Tab);
        h.run_steps(30);
        let focused = h
            .query_all_by_label(label)
            .find(|n| n.accesskit_node().is_focused())
            .map(|n| n.rect());
        if let Some(rect) = focused {
            let screen = h.ctx.content_rect();
            assert!(screen.contains_rect(rect), "focused {label} at {rect:?}");
            return;
        }
    }
    panic!("Tab never reached {label}");
}

fn press(h: &mut Harness<'_, State>, key: egui::Key) {
    h.key_press(key);
    h.run_steps(8);
}

#[test]
fn the_keyboard_alone_can_read_the_error_and_restore_a_backup() {
    for preview in [false, true] {
        let (_dir, path, _) = broken(3);
        let mut h = small(&path, preview, &"long error\n".repeat(200));
        tab_to(&mut h, "Error details");
        press(&mut h, egui::Key::Enter);
        tab_to(&mut h, "Copy error");
        tab_to(&mut h, "Backups");
        press(&mut h, egui::Key::Enter);
        wait_for_summaries(&mut h);
        press(&mut h, egui::Key::Escape);
        tab_to(&mut h, "Backups");
        press(&mut h, egui::Key::Enter);
        tab_to(&mut h, "Restore…");
        press(&mut h, egui::Key::Enter);
        tab_to(&mut h, "Restore");
        press(&mut h, egui::Key::Enter);
        assert!(h.state().recovered);
    }
}
